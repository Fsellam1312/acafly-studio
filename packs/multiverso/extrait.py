"""MULTIVERSØ : kick moyen (hauteur, enveloppe), groove par 16e et par bande, contenu des pauses."""
import numpy as np

SR = 44100
NOTES = ['C', 'C#', 'D', 'Eb', 'E', 'F', 'F#', 'G', 'Ab', 'A', 'Bb', 'B']
x = np.fromfile('audio/MULTIVERSØ.f32', dtype=np.float32).reshape(-1, 2)
m = x.mean(axis=1)
S = (x[:, 0] - x[:, 1]) / 2
bpm, off = open('bpm.txt').read().split()
bpm, off = float(bpm), int(off)
per = 60 / bpm * SR
bar = lambda b: int(off + b * 4 * per)


def fft_filter(sig, lo, hi):
    n = len(sig)
    f = np.fft.rfftfreq(n, 1 / SR)
    return np.fft.irfft(np.fft.rfft(sig) * ((f >= lo) & (f < hi)), n)


def note(f):
    k = int(round(69 + 12 * np.log2(f / 440)))
    return '%s%d' % (NOTES[k % 12], k // 12 - 1)


# ---------- kick moyen : temps des mesures 0-15 (intro) et 48-79 (drop) ----------
for name, bars in (('intro', range(0, 16)), ('drop', range(48, 80))):
    L = int(per)
    acc = np.zeros(L)
    n = 0
    for b in bars:
        for t in range(4):
            s = int(off + (b * 4 + t) * per) - 200
            acc += m[s:s + L]
            n += 1
    k = acc / n
    np.save('kick_%s.npy' % name, k)
    lo = fft_filter(k, 25, 400)
    # hauteur instantanée par passages à zéro (sur le grave)
    zc = np.where((lo[:-1] < 0) & (lo[1:] >= 0))[0]
    print('== kick moyen (%s), %d temps' % (name, n))
    for a, b in zip(zc[:-1], zc[1:]):
        t = (a - 200) / SR * 1000
        if t > 330:
            break
        if t < 0:
            continue
        f = SR / (b - a)
        amp = np.abs(lo[a:b]).max()
        print('   %6.1f ms  %6.1f Hz %-4s amp %.3f' % (t, f, note(f), amp), end='\n' if len(zc) else '')
    hi = fft_filter(k, 2000, 16000)
    he = [np.abs(hi[200 + int(i * SR / 1000): 200 + int((i + 2) * SR / 1000)]).max() for i in range(0, 40, 2)]
    print('   clic (2-16 kHz) par 2 ms :', ' '.join('%.3f' % v for v in he))
    print('   crête totale %.3f' % np.abs(k).max())

# ---------- groove : énergie par 16e et par bande, drop 48-79 ----------
print('== groove du drop (moyenne mesures 48-79), énergie relative par 16e')
bands = [('sub 30-70', 30, 70), ('basse 70-200', 70, 200), ('bas-méd 200-800', 200, 800), ('méd 800-3k', 800, 3000), ('hats 6k+', 6000, 18000), ('côtés 1k+', 1000, 18000)]
seg = m[bar(48):bar(80)]
segS = S[bar(48):bar(80)]
for name, lo_, hi_ in bands:
    sig = fft_filter(segS if 'côtés' in name else seg, lo_, hi_)
    st = per / 4
    e = np.zeros(16)
    for b in range(32):
        for i in range(16):
            a = int(b * 4 * per + i * st)
            e[i] += np.sqrt(np.mean(sig[a:a + int(st * 0.5)] ** 2))
    e /= e.max()
    print('  %-16s' % name, ' '.join('%3d' % round(v * 99) for v in e))

# ---------- basse : hauteur par 16e (mesures 48-55) ----------
print('== basse 70-400 Hz, note par croche (mesures 48-51)')
for b in range(48, 52):
    row = []
    for i in range(8):
        a = int(bar(b) + i * per / 2 + per * 0.08)
        w = m[a:a + int(per * 0.4)]
        sp = np.abs(np.fft.rfft(w * np.hanning(len(w)), 1 << 15))
        f = np.fft.rfftfreq(1 << 15, 1 / SR)
        sel = (f > 40) & (f < 400)
        row.append(note(f[sel][sp[sel].argmax()]))
    print('  mesure %d:' % b, ' '.join(row))

# ---------- pauses : notes présentes (mesures 96-102) ----------
print('== pauses : 6 notes les plus fortes par mesure (100-3000 Hz)')
for b in list(range(96, 103)) + list(range(32, 34)):
    w = m[bar(b):bar(b + 1)]
    sp = np.abs(np.fft.rfft(w * np.hanning(len(w))))
    f = np.fft.rfftfreq(len(w), 1 / SR)
    sel = (f > 100) & (f < 3000)
    fs, ss = f[sel], sp[sel]
    idx = np.argsort(ss)[::-1]
    got = []
    for i in idx:
        nn = note(fs[i])
        if nn not in got:
            got.append(nn)
        if len(got) == 6:
            break
    cen = (fs * ss).sum() / ss.sum()
    wide = np.sqrt(np.mean(S[bar(b):bar(b + 1)] ** 2)) / (np.sqrt(np.mean(w ** 2)) + 1e-9)
    print('  mesure %d: %s  centroïde %4d Hz  largeur S/M %.2f  niveau %d dB' % (b, ' '.join(got), cen, wide, 20 * np.log10(np.sqrt(np.mean(w ** 2)) + 1e-9)))

# ---------- montée avant le drop 104 : brillance et niveau par temps ----------
print('== mesures 100-104 : par temps, centroïde (Hz) / niveau (dB) / bruit (planéité)')
for t in range(100 * 4, 104 * 4 + 2):
    a = int(off + t * per)
    w = m[a:a + int(per)]
    sp = np.abs(np.fft.rfft(w * np.hanning(len(w)))) + 1e-9
    f = np.fft.rfftfreq(len(w), 1 / SR)
    flat = np.exp(np.mean(np.log(sp))) / np.mean(sp)
    print('  %d.%d: %5d / %4d / %.3f' % (t // 4, t % 4 + 1, (f * sp).sum() / sp.sum(), 20 * np.log10(np.sqrt(np.mean(w ** 2)) + 1e-9), flat))
