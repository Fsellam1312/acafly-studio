"""Mesure des rendus Forge face aux cibles de MULTIVERSØ."""
import numpy as np, struct, array, sys

SR = 44100
NOTES = ['C', 'C#', 'D', 'Eb', 'E', 'F', 'F#', 'G', 'Ab', 'A', 'Bb', 'B']
only = sys.argv[1:]


def rd(p):
    b = open(p, 'rb').read()
    pos = 12
    while True:
        cid = b[pos:pos + 4]
        n = struct.unpack('<I', b[pos + 4:pos + 8])[0]
        if cid == b'fmt ':
            ch = struct.unpack('<H', b[pos + 10:pos + 12])[0]
        if cid == b'data':
            a = np.frombuffer(b[pos + 8:pos + 8 + n], dtype=np.float32)
            return a.reshape(-1, ch)
        pos += 8 + n + (n & 1)


def note(f):
    k = int(round(69 + 12 * np.log2(max(f, 1) / 440)))
    return '%s%d' % (NOTES[k % 12], k // 12 - 1)


def filt(sig, lo, hi):
    n = len(sig)
    f = np.fft.rfftfreq(n, 1 / SR)
    return np.fft.irfft(np.fft.rfft(sig) * ((f >= lo) & (f < hi)), n)


def onset(m):
    return int(np.argmax(np.abs(m) > np.abs(m).max() * 0.05))


def decay_ms(m, lo=20, hi=20000):
    y = filt(m, lo, hi)
    e = np.sqrt(np.convolve(y ** 2, np.ones(88) / 88, 'same'))
    i = int(np.argmax(e))
    j = i + int(np.argmax(e[i:] < e[i] * 0.1))
    return (j - onset(m)) / SR * 1000


def zc_track(m, lo, hi, until_ms):
    y = filt(m, lo, hi)
    o = onset(m)
    zc = np.where((y[:-1] < 0) & (y[1:] >= 0))[0]
    out = []
    for a, b in zip(zc[:-1], zc[1:]):
        t = (a - o) / SR * 1000
        if t > until_ms:
            break
        if t >= 0:
            out.append((t, SR / (b - a), np.abs(y[a:b]).max()))
    return out


def stft_track(m, lo, hi, ms, hop=4, n=4096):
    o = onset(m) - 400
    out = []
    for t in np.arange(0, ms, hop):
        i = int(o + t * SR / 1000)
        w = m[max(i, 0):max(i, 0) + 1024]
        if len(w) < 1024:
            break
        sp = np.abs(np.fft.rfft(w * np.hanning(1024), n))
        f = np.fft.rfftfreq(n, 1 / SR)
        sel = (f > lo) & (f < hi)
        out.append((t, f[sel][sp[sel].argmax()], sp[sel].max()))
    return out


def bands(m, ms=40):
    o = onset(m)
    w = m[o:o + int(ms * SR / 1000)]
    sp = np.abs(np.fft.rfft(w * np.hanning(len(w)), 1 << 14)) ** 2
    f = np.fft.rfftfreq(1 << 14, 1 / SR)
    edges = [200, 500, 1000, 2000, 3000, 4500, 6000, 8000, 10000, 13000, 17000]
    v = [10 * np.log10(sp[(f >= lo) & (f < hi)].sum() + 1e-12) for lo, hi in zip(edges[:-1], edges[1:])]
    mx = max(v)
    return ' '.join('%d' % (q - mx) for q in v)


def peaks(m, ms, lo=200, k=5):
    o = onset(m)
    w = m[o:o + int(ms * SR / 1000)]
    sp = np.abs(np.fft.rfft(w * np.hanning(len(w)), 1 << 15))
    f = np.fft.rfftfreq(1 << 15, 1 / SR)
    sp = sp * (f > lo)
    out = []
    for p in np.argsort(sp)[::-1]:
        if all(abs(f[p] - q) > 120 for q in out):
            out.append(f[p])
        if len(out) == k:
            break
    return ' '.join('%d' % q for q in sorted(out))


R = 'rendus/'
def want(n):
    return not only or any(o.lower() in n.lower() for o in only)


if want('kick'):
    m = rd(R + 'MV Kick Multiverso.wav').mean(axis=1)
    print('== KICK  (cible : 108@4 96@13 86@23 76@35 68@48 61@63 57@79 | amp .70 .74 .77 .78 .76 .70 .55 puis .20@97)')
    tr = zc_track(m, 25, 400, 130)
    pk = max(a for _, _, a in tr) or 1
    print('   ' + ' '.join('%.0f@%.0f(%.2f)' % (f, t, a / pk * 0.78) for t, f, a in tr))
    print('   clic 2-16k / corps : %.3f' % (np.abs(filt(m, 2000, 16000))[onset(m):onset(m) + 880].max() / np.abs(m).max()))

if want('bounce'):
    m = rd(R + 'MV Bounce Multiverso.wav').mean(axis=1)
    print('== BOUNCE (cible, pas 4 ms dès la montée : 355 301 280 258 237 215 205 194 183 172 161 151 140 129 → C3 ; ampl. max ~60 ms après début, -20 dB ~85 ms plus tard)')
    tr = stft_track(m, 120, 900, 220)
    i0 = next(i for i, x in enumerate(tr) if x[2] > max(v for _, _, v in tr) * 0.25)
    sub = tr[i0:i0 + 40]
    pk = max(v for _, _, v in sub)
    print('   ' + ' '.join('%d' % f for _, f, _ in sub[:16]))
    print('   ampl. ' + ' '.join('%d' % (v / pk * 160) for _, _, v in sub[::2]))
    print('   pics', peaks(m, 100, 100))

if want('sub'):
    m = rd(R + 'MV Sub Multiverso.wav').mean(axis=1)
    tr = zc_track(m, 20, 300, 100)
    print('== SUB (cible C2 65 Hz) :', ' '.join('%.1f' % f for _, f, _ in tr[2:8]), ' harmoniques', peaks(m, 100, 40))

for n, tgt_d, tgt_b in (('MV Hat Multiverso', 74, '-31 -34 -27 -23 -10 -3 0 0 -4 -9'), ('MV Hat Ouvert Multiverso', 120, '-29 -25 -20 -21 -9 -3 0 0 -5 -10')):
    if want(n.split()[1] + (' ouvert' if 'Ouvert' in n else '')) or want('hat'):
        m = rd(R + n + '.wav').mean(axis=1)
        print('== %s : décr. %.0f ms (cible %d) ; bandes %s' % (n, decay_ms(m, 6000), tgt_d, bands(m)))
        print('   cible bandes        %s' % tgt_b)

if want('metal'):
    m = rd(R + 'MV Perc Metal Multiverso.wav').mean(axis=1)
    print('== PERC MÉTAL : décr. %.0f ms (cible 50) ; pics %s (cible 718 901 1060 1380 1617)' % (decay_ms(m, 800), peaks(m, 60)))
    print('   bandes %s\n   cible  -15 0 -1 -13 -14 -21 -22 -21 -26 -25' % bands(m, 60))
if want('bongo'):
    m = rd(R + 'MV Perc Bongo Multiverso.wav').mean(axis=1)
    print('== BONGO : décr. %.0f ms (cible 60) ; pics %s (cible 409 567 826 982 1138)' % (decay_ms(m, 300), peaks(m, 60)))
    print('   bandes %s\n   cible  -9 0 -2 -10 -17 -22 -29 -36 -41 -48' % bands(m, 60))

if want('stab'):
    m = rd(R + 'MV Stab Majeur Multiverso.wav').mean(axis=1)
    o = onset(m)
    w = m[o:o + SR // 2]
    sp = np.abs(np.fft.rfft(w * np.hanning(len(w))))
    f = np.fft.rfftfreq(len(w), 1 / SR)
    sel = (f > 100) & (f < 3000)
    got = []
    for i in np.argsort(sp[sel])[::-1]:
        nn = note(f[sel][i])
        if nn not in got:
            got.append(nn)
        if len(got) == 6:
            break
    c = (f[sel] * sp[sel]).sum() / sp[sel].sum()
    print('== STAB : notes %s, centroïde %d Hz (cible G4 E4 C5 G6 E6 C7 / 731-1113 Hz)' % (' '.join(got), c))

if want('lead'):
    x = rd(R + 'MV Lead Glisse Multiverso.wav')
    m = x.mean(axis=1)
    o = onset(m)
    w = m[o:o + SR // 3]
    sp = np.abs(np.fft.rfft(w * np.hanning(len(w))))
    f = np.fft.rfftfreq(len(w), 1 / SR)
    sel = (f > 100) & (f < 3000)
    c = (f[sel] * sp[sel]).sum() / sp[sel].sum()
    S = (x[:, 0] - x[:, 1]) / 2
    print('== LEAD : centroïde %d Hz (cible ~1200), largeur S/M %.2f (cible 0.04)' % (c, np.sqrt(np.mean(S ** 2)) / np.sqrt(np.mean(m ** 2))))

if want('montee'):
    m = rd(R + 'MV Montee 2 mesures.wav').mean(axis=1)
    per = int(60 / 166 * SR)
    print('== MONTÉE (cible centroïde 1500→5500 Hz, niveau +15 dB sur les 2 dernières mesures)')
    row = []
    for t in range(9):
        w = m[t * per:(t + 1) * per]
        sp = np.abs(np.fft.rfft(w * np.hanning(len(w)))) + 1e-9
        f = np.fft.rfftfreq(len(w), 1 / SR)
        row.append('%d/%d' % ((f * sp).sum() / sp.sum(), 20 * np.log10(np.sqrt(np.mean(w ** 2)) + 1e-9)))
    print('   ' + ' '.join(row))

if want('impact'):
    m = rd(R + 'MV Impact Multiverso.wav').mean(axis=1)
    tr = zc_track(m, 20, 200, 600)
    print('== IMPACT : longueur -40 dB %.1f s ; hauteur' % (np.argmax(np.convolve(np.abs(m), np.ones(441) / 441, 'same')[::-1] > np.abs(m).max() * 0.01) and (len(m) - np.argmax(np.convolve(np.abs(m), np.ones(441) / 441, 'same')[::-1] > np.abs(m).max() * 0.01)) / SR),
          ' '.join('%.0f@%.0f' % (f, t) for t, f, _ in tr[::4][:10]))
