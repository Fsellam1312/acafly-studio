"""Analyse rapide : BPM, tonalité, énergie par bande, profil du kick."""
import sys, numpy as np

SR = 44100
NOTES = ['C', 'C#', 'D', 'Eb', 'E', 'F', 'F#', 'G', 'Ab', 'A', 'Bb', 'B']


def load(p):
    x = np.fromfile(p, dtype=np.float32).reshape(-1, 2)
    return x.mean(axis=1)


def onset_env(m, hop=512):
    n = len(m) // hop
    fr = m[:n * hop].reshape(n, hop)
    win = np.hanning(1024)
    spec = []
    for i in range(0, len(m) - 1024, hop):
        spec.append(np.abs(np.fft.rfft(m[i:i + 1024] * win))[:200])
    s = np.log1p(np.array(spec) * 10)
    flux = np.maximum(0, np.diff(s, axis=0)).sum(axis=1)
    return flux


def bpm(m):
    hop = 512
    seg = m[len(m) // 4: len(m) // 4 + SR * 60]
    f = onset_env(seg, hop)
    f = f - f.mean()
    ac = np.correlate(f, f, 'full')[len(f) - 1:]
    fps = SR / hop
    best = None
    for b in np.arange(120, 190, 0.25):
        lag = 60 / b * fps
        sc = sum(np.interp(lag * k, np.arange(len(ac)), ac) for k in (1, 2, 4))
        if best is None or sc > best[1]:
            best = (b, sc)
    return best[0]


def chroma(m, lo=60, hi=2000):
    n = 8192
    c = np.zeros(12)
    win = np.hanning(n)
    freqs = np.fft.rfftfreq(n, 1 / SR)
    sel = (freqs > lo) & (freqs < hi)
    midi = 69 + 12 * np.log2(freqs[sel] / 440)
    pc = np.round(midi).astype(int) % 12
    for i in range(0, len(m) - n, n * 4):
        s = np.abs(np.fft.rfft(m[i:i + n] * win))[sel] ** 2
        np.add.at(c, pc, s)
    return c / c.max()


MAJ = np.array([6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88])
MIN = np.array([6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17])


def key(c):
    best = []
    for r in range(12):
        for name, prof in (('maj', MAJ), ('min', MIN)):
            best.append((np.corrcoef(np.roll(prof, r), c)[0, 1], NOTES[r] + ' ' + name))
    best.sort(reverse=True)
    return best[:3]


def bass_notes(m):
    # hauteur dominante 30-200 Hz par fenêtres
    n = 16384
    freqs = np.fft.rfftfreq(n, 1 / SR)
    sel = (freqs > 30) & (freqs < 200)
    hist = {}
    for i in range(0, len(m) - n, n):
        s = np.abs(np.fft.rfft(m[i:i + n] * np.hanning(n)))[sel]
        f = freqs[sel][s.argmax()]
        k = int(round(69 + 12 * np.log2(f / 440)))
        hist[k] = hist.get(k, 0) + 1
    top = sorted(hist.items(), key=lambda x: -x[1])[:6]
    return [(NOTES[k % 12] + str(k // 12 - 1), c) for k, c in top]


def bands(m):
    s = np.abs(np.fft.rfft(m[len(m) // 3: len(m) // 3 + SR * 30])) ** 2
    f = np.fft.rfftfreq(SR * 30, 1 / SR)
    out = []
    for lo, hi in ((20, 60), (60, 150), (150, 500), (500, 2000), (2000, 6000), (6000, 16000)):
        out.append(10 * np.log10(s[(f >= lo) & (f < hi)].sum() + 1e-9))
    mx = max(out)
    return [round(x - mx, 1) for x in out]


for p in sys.argv[1:]:
    m = load(p)
    c = chroma(m)
    print('==', p.split('/')[-1], '%.0f s' % (len(m) / SR))
    print('  BPM', bpm(m))
    print('  tonalité', [(round(a, 2), b) for a, b in key(c)])
    print('  basses', bass_notes(m))
    print('  bandes (sub,bas,bas-méd,méd,haut-méd,aigu) dB', bands(m))
    rms = np.sqrt(np.mean(m[:len(m) // SR * SR].reshape(-1, SR) ** 2, axis=1))
    print('  énergie par 8 s', ' '.join('%d' % (20 * np.log10(x + 1e-9)) for x in rms[::8]))
