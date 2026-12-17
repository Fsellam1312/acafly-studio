//! Mini-hôte CLAP : charge la DLL compilée comme un DAW, joue des notes, vérifie le son,
//! les paramètres exposés et la sauvegarde/rechargement de l'état.
//! Lancer `cargo build --release` avant (la DLL testée est target/release/acafly_forge.dll).

use clap_sys::audio_buffer::clap_audio_buffer;
use clap_sys::entry::clap_plugin_entry;
use clap_sys::events::*;
use clap_sys::ext::params::{clap_plugin_params, CLAP_EXT_PARAMS};
use clap_sys::ext::state::{clap_plugin_state, CLAP_EXT_STATE};
use clap_sys::factory::plugin_factory::{clap_plugin_factory, CLAP_PLUGIN_FACTORY_ID};
use clap_sys::host::clap_host;
use clap_sys::plugin::clap_plugin;
use clap_sys::process::clap_process;
use clap_sys::stream::{clap_istream, clap_ostream};
use clap_sys::version::CLAP_VERSION;
use std::ffi::{c_char, c_void, CStr, CString};
use std::ptr::{null, null_mut};

unsafe extern "C" fn h_ext(_: *const clap_host, _: *const c_char) -> *const c_void {
    null()
}
unsafe extern "C" fn h_nop(_: *const clap_host) {}

struct Evs(Vec<clap_event_note>);
unsafe extern "C" fn ev_size(l: *const clap_input_events) -> u32 {
    (*((*l).ctx as *const Evs)).0.len() as u32
}
unsafe extern "C" fn ev_get(l: *const clap_input_events, i: u32) -> *const clap_event_header {
    let evs: &Evs = &*((*l).ctx as *const Evs);
    &evs.0[i as usize].header
}
unsafe extern "C" fn out_push(_: *const clap_output_events, _: *const clap_event_header) -> bool {
    true
}

fn note(on: bool, time: u32, key: i16) -> clap_event_note {
    clap_event_note {
        header: clap_event_header {
            size: std::mem::size_of::<clap_event_note>() as u32,
            time,
            space_id: CLAP_CORE_EVENT_SPACE_ID,
            type_: if on { CLAP_EVENT_NOTE_ON } else { CLAP_EVENT_NOTE_OFF },
            flags: 0,
        },
        note_id: -1,
        port_index: 0,
        channel: 0,
        key,
        velocity: 0.9,
    }
}

/// Rend `blocks` blocs de 512 avec les événements du premier ; renvoie la crête.
unsafe fn render(p: *const clap_plugin, evs: Vec<clap_event_note>, blocks: usize) -> f32 {
    let n = 512u32;
    let mut l = vec![0f32; n as usize];
    let mut r = vec![0f32; n as usize];
    let mut peak = 0f32;
    let mut first = Evs(evs);
    let empty = Evs(Vec::new());
    for b in 0..blocks {
        let mut ch = [l.as_mut_ptr(), r.as_mut_ptr()];
        let mut out = clap_audio_buffer { data32: ch.as_mut_ptr(), data64: null_mut(), channel_count: 2, latency: 0, constant_mask: 0 };
        let ctx: *const Evs = if b == 0 { &mut first } else { &empty };
        let inp = clap_input_events { ctx: ctx as *mut c_void, size: Some(ev_size), get: Some(ev_get) };
        let outp = clap_output_events { ctx: null_mut(), try_push: Some(out_push) };
        let proc_ = clap_process {
            steady_time: (b as i64) * n as i64,
            frames_count: n,
            transport: null(),
            audio_inputs: null(),
            audio_outputs: &mut out,
            audio_inputs_count: 0,
            audio_outputs_count: 1,
            in_events: &inp,
            out_events: &outp,
        };
        ((*p).process.unwrap())(p, &proc_);
        for i in 0..n as usize {
            assert!(l[i].is_finite() && r[i].is_finite(), "échantillon non fini");
            peak = peak.max(l[i].abs()).max(r[i].abs());
        }
    }
    peak
}

unsafe extern "C" fn os_write(s: *const clap_ostream, buf: *const c_void, size: u64) -> i64 {
    let v = &mut *((*s).ctx as *mut Vec<u8>);
    v.extend_from_slice(std::slice::from_raw_parts(buf as *const u8, size as usize));
    size as i64
}
struct Rd(Vec<u8>, usize);
unsafe extern "C" fn is_read(s: *const clap_istream, buf: *mut c_void, size: u64) -> i64 {
    let r = &mut *((*s).ctx as *mut Rd);
    let k = (r.0.len() - r.1).min(size as usize);
    std::ptr::copy_nonoverlapping(r.0[r.1..].as_ptr(), buf as *mut u8, k);
    r.1 += k;
    k as i64
}

#[test]
fn hote_clap() {
    let dll = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("target/release/acafly_forge.dll");
    assert!(dll.exists(), "compiler d'abord : cargo build --release");
    unsafe {
        let lib = libloading::Library::new(&dll).unwrap();
        let entry: libloading::Symbol<*const clap_plugin_entry> = lib.get(b"clap_entry\0").unwrap();
        let entry = &**entry;
        let path = CString::new(dll.to_string_lossy().as_bytes()).unwrap();
        assert!((entry.init.unwrap())(path.as_ptr()));
        let fac = (entry.get_factory.unwrap())(CLAP_PLUGIN_FACTORY_ID.as_ptr()) as *const clap_plugin_factory;
        assert!(!fac.is_null());
        assert_eq!(((*fac).get_plugin_count.unwrap())(fac), 1);
        let desc = ((*fac).get_plugin_descriptor.unwrap())(fac, 0);
        let id = CStr::from_ptr((*desc).id);
        assert_eq!(id.to_str().unwrap(), "com.acafly.forge");

        let name = CString::new("hote-test").unwrap();
        let ver = CString::new("1").unwrap();
        let host = clap_host {
            clap_version: CLAP_VERSION,
            host_data: null_mut(),
            name: name.as_ptr(),
            vendor: name.as_ptr(),
            url: name.as_ptr(),
            version: ver.as_ptr(),
            get_extension: Some(h_ext),
            request_restart: Some(h_nop),
            request_process: Some(h_nop),
            request_callback: Some(h_nop),
        };
        let p = ((*fac).create_plugin.unwrap())(fac, &host, (*desc).id);
        assert!(!p.is_null());
        assert!(((*p).init.unwrap())(p));

        // 9 paramètres : volume + 8 macros
        let params = ((*p).get_extension.unwrap())(p, CLAP_EXT_PARAMS.as_ptr()) as *const clap_plugin_params;
        assert_eq!(((*params).count.unwrap())(p), 9);

        assert!(((*p).activate.unwrap())(p, 48000.0, 1, 4096));
        assert!(((*p).start_processing.unwrap())(p));
        let silence = render(p, Vec::new(), 4);
        assert!(silence < 1e-4, "bruit sans note : {silence}");
        let joue = render(p, vec![note(true, 100, 60), note(true, 300, 64)], 20);
        println!("crête avec notes : {joue:.3}");
        assert!(joue > 0.01, "aucun son : {joue}");
        render(p, vec![note(false, 0, 60), note(false, 0, 64)], 200);

        // état : sauvegarde puis rechargement (comme à la réouverture d'un projet DAW)
        let st = ((*p).get_extension.unwrap())(p, CLAP_EXT_STATE.as_ptr()) as *const clap_plugin_state;
        let mut buf: Vec<u8> = Vec::new();
        let os = clap_ostream { ctx: &mut buf as *mut _ as *mut c_void, write: Some(os_write) };
        assert!(((*st).save.unwrap())(p, &os));
        assert!(!buf.is_empty());
        ((*p).stop_processing.unwrap())(p);
        ((*p).deactivate.unwrap())(p);
        let mut rd = Rd(buf, 0);
        let is = clap_istream { ctx: &mut rd as *mut _ as *mut c_void, read: Some(is_read) };
        assert!(((*st).load.unwrap())(p, &is), "rechargement de l'état refusé");
        assert!(((*p).activate.unwrap())(p, 44100.0, 1, 4096));
        assert!(((*p).start_processing.unwrap())(p));
        let rejoue = render(p, vec![note(true, 0, 48)], 20);
        assert!(rejoue > 0.01, "aucun son après rechargement : {rejoue}");

        // rechargement pendant la lecture (rappel de preset, annulation dans le DAW)
        let mut buf2: Vec<u8> = Vec::new();
        let os2 = clap_ostream { ctx: &mut buf2 as *mut _ as *mut c_void, write: Some(os_write) };
        assert!(((*st).save.unwrap())(p, &os2));
        let mut rd2 = Rd(buf2, 0);
        let is2 = clap_istream { ctx: &mut rd2 as *mut _ as *mut c_void, read: Some(is_read) };
        assert!(((*st).load.unwrap())(p, &is2), "rechargement à chaud refusé");
        let chaud = render(p, vec![note(true, 0, 55)], 20);
        assert!(chaud > 0.01, "aucun son après rechargement à chaud : {chaud}");

        ((*p).stop_processing.unwrap())(p);
        ((*p).deactivate.unwrap())(p);
        ((*p).destroy.unwrap())(p);
        (entry.deinit.unwrap())();
    }
}
