"""Mesure moyenne du drop (48-79) : suivi de hauteur fin, enveloppes par bande, spectres des percs."""
import numpy as np

SR = 44100
NOTES = ['C', 'C#', 'D', 'Eb', 'E', 'F', 'F#', 'G', 'Ab', 'A', 'Bb', 'B']
x = np.fromfile('audio/MULTIVERSØ.f32', dtype=np.float32).reshape(-1, 2)
bpm, off = open('bpm.txt').read().split()
bpm, off = float(bpm), int(off)
per = 60 / bpm * SR
BL = int(4 * per)
acc = np.zeros((BL, 2))
for b in range(48, 80):
    s = int(off + b * 4 * per)
    acc += x[s:s + BL]
acc /= 32
np.save('bar_drop.npy', acc)
M = acc.mean(axis=1)
Sd = (acc[:, 0] - acc[:, 1]) / 2
st = per / 4


def note(f):
    k = int(round(69 + 12 * np.log2(f / 440)))
    return '%s%d' % (NOTES[k % 12], k // 12 - 1)


def stft_peak(sig, a, dur_ms, lo, hi, hop_ms=4, n=4096):
    out = []
    for t in np.arange(0, dur_ms, hop_ms):
        i = int(a + t * SR / 1000)
        w = sig[i:i + 1024]
        if len(w) < 1024:
            break
        sp = np.abs(np.fft.rfft(w * np.hanning(1024), n))
        f = np.fft.rfftfreq(n, 1 / SR)
        sel = (f > lo) & (f < hi)
        j = sp[sel].argmax()
        out.append((t, f[sel][j], sp[sel][j]))
    return out


print('== 16e n°4 (bounce) : hauteur 120-900 Hz')
a = int(3 * st)
for t, f, v in stft_peak(M, a - 400, 200, 120, 900):
    print('  %5.0f ms %6.1f Hz %-4s %.2f' % (t, f, note(f), v))
print('== 16e n°2-3 (sub) : hauteur 30-200 Hz')
for t, f, v in stft_peak(M, int(st) - 400, 260, 30, 200, hop_ms=10, n=16384):
    print('  %5.0f ms %6.1f Hz %-4s %.2f' % (t, f, note(f), v))


def env(sig, lo, hi, a, ms, hop=2):
    n = len(sig)
    f = np.fft.rfftfreq(n, 1 / SR)
    y = np.fft.irfft(np.fft.rfft(sig) * ((f >= lo) & (f < hi)), n)
    return [np.sqrt(np.mean(y[a + int(t * SR / 1000): a + int((t + hop) * SR / 1000)] ** 2)) for t in range(0, ms, hop)]


def decay(e, hop=2):
    pk = max(e)
    i = int(np.argmax(e))
    for j in range(i, len(e)):
        if e[j] < pk * 0.1:
            return (j - i) * hop
    return len(e) * hop


def spectre(sig, a, ms):
    w = sig[a:a + int(ms * SR / 1000)]
    sp = np.abs(np.fft.rfft(w * np.hanning(len(w)), 1 << 14)) ** 2
    f = np.fft.rfftfreq(1 << 14, 1 / SR)
    edges = [200, 500, 1000, 2000, 3000, 4500, 6000, 8000, 10000, 13000, 17000]
    v = [10 * np.log10(sp[(f >= lo) & (f < hi)].sum() + 1e-12) for lo, hi in zip(edges[:-1], edges[1:])]
    mx = max(v)
    peaks = np.argsort(sp * (f > 200))[::-1]
    pk = []
    for p in peaks:
        if all(abs(f[p] - q) > 150 for q in pk):
            pk.append(f[p])
        if len(pk) == 5:
            break
    return ' '.join('%d' % (q - mx) for q in v), ' '.join('%d' % q for q in sorted(pk))


print('== hats (6k+) : 16e n°2 décroissance (-20 dB) en ms, spectre 200..17k par bande (dB rel.)')
for slot in (1, 3, 5, 9, 13):
    a = int(slot * st)
    e = env(M, 6000, 18000, a - 100, 120)
    sp, pk = spectre(M - np.convolve(M, np.ones(8) / 8, 'same'), a, 40)
    print('  16e %2d: décr. %3d ms  spectre %s' % (slot + 1, decay(e), sp))
print('== percs larges (côtés 1k+), 16e n°8 et 11')
for slot in (7, 10):
    a = int(slot * st)
    e = env(Sd, 800, 18000, a - 100, 200)
    sp, pk = spectre(Sd, a, 60)
    print('  16e %2d: décr. %3d ms  spectre %s  pics %s Hz' % (slot + 1, decay(e), sp, pk))
    for t, f, v in stft_peak(Sd, a - 200, 60, 300, 6000, hop_ms=6)[:8]:
        print('      %3.0f ms %6.0f Hz %-4s' % (t, f, note(f)))
print('== médium (800-3k) 16e n°4 et 12 : décroissance, spectre')
for slot in (3, 11):
    a = int(slot * st)
    e = env(M, 800, 3000, a - 100, 200)
    sp, pk = spectre(M, a, 60)
    print('  16e %2d: décr. %3d ms  spectre %s  pics %s Hz' % (slot + 1, decay(e), sp, pk))
