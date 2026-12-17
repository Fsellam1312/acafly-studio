"""MULTIVERSØ : grille exacte (BPM, phase), kick moyen, groove par 16e, sections."""
import numpy as np

SR = 44100
x = np.fromfile('audio/MULTIVERSØ.f32', dtype=np.float32).reshape(-1, 2)
m = x.mean(axis=1)
side = (x[:, 0] - x[:, 1]) / 2


def bandpass_env(sig, lo, hi, hop=64):
    # filtre par FFT par blocs (simple) puis enveloppe RMS
    n = 1 << 16
    out = np.zeros_like(sig)
    win = np.hanning(n)
    f = np.fft.rfftfreq(n, 1 / SR)
    mask = ((f >= lo) & (f < hi)).astype(float)
    for i in range(0, len(sig) - n, n // 2):
        out[i:i + n] += np.fft.irfft(np.fft.rfft(sig[i:i + n] * win) * mask, n)
    e = np.sqrt(np.convolve(out ** 2, np.ones(hop) / hop, 'same'))
    return out, e


low, el = bandpass_env(m, 30, 150)
# onsets du kick : montées de l'enveloppe grave
d = np.diff(el[::32])
cand = np.where((d > np.percentile(d, 99.5)))[0] * 32
ons = []
for c in cand:
    if not ons or c - ons[-1] > SR * 0.2:
        ons.append(c)
ons = np.array(ons)
# BPM fin : régression sur les onsets proches d'une grille
best = None
for bpm in np.arange(165.5, 168.0, 0.01):
    per = 60 / bpm * SR
    ph = np.angle(np.exp(2j * np.pi * ons / per).mean())
    sc = np.abs(np.exp(2j * np.pi * ons / per).mean())
    if best is None or sc > best[1]:
        best = (bpm, sc, ph)
bpm, sc, ph = best
per = 60 / bpm * SR
off = (ph / (2 * np.pi)) * per % per
print('BPM %.2f  cohérence %.3f  1er temps à %.4f s  (%d onsets)' % (bpm, sc, off / SR, len(ons)))

beats = np.arange(off, len(m) - per, per).astype(int)
nb = len(beats)
# énergie par temps : sections
eb = np.array([np.sqrt(np.mean(m[b:b + int(per)] ** 2)) for b in beats])
kb = np.array([el[b:b + int(per * 0.25)].max() for b in beats])
print('sections (par mesure : dB global / kick présent)')
line = []
for i in range(0, nb - 4, 4):
    line.append('%3d:%d%s' % (i // 4, 20 * np.log10(eb[i:i + 4].mean() + 1e-9), 'K' if kb[i:i + 4].mean() > 0.05 else '.'))
for i in range(0, len(line), 12):
    print(' '.join(line[i:i + 12]))
np.save('beats.npy', beats)
open('bpm.txt', 'w').write('%.3f %d' % (bpm, off))
