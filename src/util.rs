//! Chemins de données, écriture atomique, journal.

use std::io::Write;
use std::path::{Path, PathBuf};

pub fn data_dir() -> PathBuf {
    let base = dirs::audio_dir().unwrap_or_else(|| dirs::home_dir().unwrap_or_default().join("Music"));
    base.join("acaFly Studio")
}
pub fn library_dir() -> PathBuf {
    data_dir().join("Library")
}
pub fn projects_dir() -> PathBuf {
    data_dir().join("Projects")
}
pub fn exports_dir() -> PathBuf {
    data_dir().join("Exports")
}
pub fn presets_dir() -> PathBuf {
    data_dir().join("Presets")
}
pub fn logs_dir() -> PathBuf {
    data_dir().join("logs")
}
/// Wavetables Serum de l'utilisateur (lecture seule)
pub fn xfer_tables_dir() -> PathBuf {
    dirs::document_dir().unwrap_or_default().join("Xfer").join("Serum 2 Presets").join("Tables")
}

pub fn ensure_dirs() {
    for d in [library_dir(), projects_dir(), exports_dir(), presets_dir(), logs_dir()] {
        let _ = std::fs::create_dir_all(d);
    }
}

/// Écrit dans un fichier temporaire puis renomme : jamais de fichier à moitié écrit.
pub fn write_atomic(path: &Path, data: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp~");
    {
        let mut f = std::fs::File::create(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
        f.write_all(data).map_err(|e| e.to_string())?;
        f.sync_all().map_err(|e| e.to_string())?;
    }
    std::fs::rename(&tmp, path).map_err(|e| format!("{}: {e}", path.display()))
}

pub fn log(msg: &str) {
    let path = logs_dir().join("acafly.log");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "[{t}] {msg}");
    }
}

/// Nom de fichier sûr pour Windows.
pub fn safe_name(s: &str) -> String {
    let mut out: String = s
        .chars()
        .map(|c| if "<>:\"/\\|?*".contains(c) || c.is_control() { '_' } else { c })
        .collect();
    out = out.trim().trim_end_matches('.').to_string();
    if out.is_empty() { "sans titre".into() } else { out }
}

pub fn now_stamp() -> String {
    // AAAA-MM-JJ HHhMM en heure locale approximée (UTC + décalage Windows non disponible sans dépendance)
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let local = secs + local_offset_secs();
    let days = local.div_euclid(86400);
    let rem = local.rem_euclid(86400);
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02} {:02}h{:02}", rem / 3600, (rem % 3600) / 60)
}

fn local_offset_secs() -> i64 {
    // Europe/Paris : +1 h, +2 h en heure d'été (dernier dimanche de mars → dernier dimanche d'octobre)
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let (y, m, d) = civil_from_days(secs.div_euclid(86400));
    let last_sunday = |month: u32| -> u32 {
        let days_in = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][(month - 1) as usize];
        let dn = days_from_civil(y, month, days_in);
        let wd = (dn + 4).rem_euclid(7) as u32; // 0 = dimanche
        days_in - wd
    };
    let summer = (m > 3 && m < 10) || (m == 3 && d >= last_sunday(3)) || (m == 10 && d < last_sunday(10));
    if summer { 7200 } else { 3600 }
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z.rem_euclid(146097);
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let m = m as i64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

/// Position en ticks → « mesure.temps.double-croche », à partir de 1.
pub fn tick_label(t: i64) -> String {
    use crate::seq::model::{BAR, PPQ};
    let t = t.max(0);
    format!("{}.{}.{}", t / BAR + 1, (t % BAR) / PPQ + 1, (t % PPQ) / (PPQ / 4) + 1)
}

pub fn note_name(n: i32) -> String {
    const N: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    // C3 = 60
    format!("{}{}", N[n.rem_euclid(12) as usize], n.div_euclid(12) - 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn noms() {
        assert_eq!(note_name(60), "C3");
        assert_eq!(note_name(69), "A3");
        assert_eq!(safe_name("a/b:c"), "a_b_c");
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(days_from_civil(2026, 10, 30), 20756);
    }
}
