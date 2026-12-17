# Brief — Moteur de synthèse Forge v2 (acaFly Studio)

**Pour :** Claude Opus 5.5, en session Claude Code sur `C:\Users\Fay\acafly-studio`
**Auteur de la demande :** Fayçal
**Objet :** faire passer le synthé **Forge** du niveau v1 (wavetable + sample)
à un moteur moderne : **granulaire**, **resynthèse spectrale (FFT)**, matrice de
modulation étendue, et effets de qualité. Travail incrémental, validé par lots.

> Ce brief est fondé sur des techniques de DSP audio standard et publiques
> (synthèse granulaire, FFT/phase-vocoder, filtres à variable d'état, etc.).
> Il ne dérive d'aucun binaire tiers et n'en reproduit ni le code, ni les
> formats propriétaires, ni l'interface.

---

## 0. Contraintes du projet (à respecter absolument)

- **Langage/stack** : Rust, `eframe`/`egui` + `cpal`. Exe autonome, **pas de VST3**.
- **Build** : `cargo build --release` avec `jobs=4` obligatoire, `PATH` incluant
  `~/.cargo/bin`, puis recopier l'exe vers
  `%LOCALAPPDATA%\Programs\acaFly Studio\acaFly Studio.exe`.
- **Fins de ligne** : tous les fichiers source en **LF**. Ne jamais convertir en
  CRLF ni ré-encoder. (`grep -c $'\r$'` sous Git Bash ment : vérifier par octets.)
- **UI** : doit tenir à **1180 px de large** (écran 1280×800, barre à gauche).
  Ne pas démarrer maximisé. Beaucoup de glyphes egui manquent : tester via
  `glyphes_disponibles` avant d'introduire un symbole.
- **Tests visuels** : `ACAFLY_TAB=forge|grid|lib`, `ACAFLY_TRACK=n`.
- **Règle de Fayçal** : **ne pas coder une nouvelle grosse brique sans son
  accord.** Chaque module ci-dessous est un lot à faire valider AVANT code.
  Proposer le plan du lot, attendre le feu vert, puis implémenter + tests.
- **Non-régression** : le chemin v1 (wavetable + sample, 2 filtres, 4 env, 8 LFO,
  8 macros, matrice, 12 FX, export WAV + stems) doit continuer de marcher.
  Migrer les anciens presets au chargement (comme le bouton Filtre migré jadis).

---

## 1. Architecture moteur visée

Forge est un synthé polyphonique à voix. Cible : un graphe de voix où chaque voix
est une chaîne `Sources → Filtres → Ampli` pilotée par les modulateurs, puis un
bus d'effets global.

```
Voix (par note active)
  Sources  : [Osc A | Osc B | Sub | Noise]  → chaque Osc a un mode :
             Wavetable (v1) · Sample (v1) · Granulaire (v2) · Spectral (v2)
  Mixage   : niveaux + pan + routage série/parallèle vers les filtres
  Filtres  : Filtre 1, Filtre 2 (routage ser/par)
  Ampli    : enveloppe d'ampli → sortie voix
Modulateurs (par voix) : 4 enveloppes, 8 LFO, 8 macros, vélocité, aftertouch,
  note, aléatoire → Matrice de modulation (source × destination × profondeur)
Global : somme des voix → chaîne FX (12) → sortie / export
```

**Traitement par blocs** : tout le DSP travaille par buffers (p. ex. 64–128
frames) à `f32`, taux d'échantillonnage depuis `cpal`. Les modulateurs sont
évalués une fois par bloc (ou par sous-bloc pour les enveloppes rapides) pour le
coût, avec lissage (ramps) des paramètres pour éviter les clics.

**Perf** : viser le temps réel sur beaucoup de voix. Prévoir des buffers
réutilisés (pas d'alloc dans la boucle audio), et laisser la porte ouverte au SIMD
(`std::simd` ou boucles auto-vectorisables) une fois la correction DSP validée.

---

## 2. LOT A — Oscillateur granulaire

**But** : un mode d'oscillateur qui lit un échantillon (ou une wavetable) via des
**grains** superposés, pour des textures, des nappes et des effets de time/pitch.

### Principe (synthèse granulaire standard)
- Un **grain** = une courte tranche de l'échantillon source (p. ex. 5–100 ms),
  multipliée par une **enveloppe de fenêtre** (Hann, Tukey, trapèze) pour éviter
  les discontinuités.
- Un **ordonnanceur** lance de nouveaux grains à un **débit** donné (grains/s, ou
  dérivé d'une densité + taille). Plusieurs grains jouent en parallèle
  (polyphonie de grains, p. ex. 8–64 par voix).
- Chaque grain a : position de départ dans la source, taille, pitch (ré-échant.
  linéaire ou cubique), pan, gain.
- **Découplage temps/hauteur** : la position de lecture dans la source avance à
  une vitesse indépendante du pitch des grains → time-stretch et pitch-shift
  séparés.

### Paramètres exposés
- `position` (0..1 dans la source) + `spray` (dispersion aléatoire de position)
- `taille` grain (ms) + `jitter` de taille
- `densité` / `débit` + `jitter` de débit
- `pitch` (demi-tons) + `spread` de pitch + `pitch aléatoire`
- `forme de fenêtre`, `pan spread`, `nombre max de grains`
- `direction` (avant / arrière / aléatoire), `lecture libre` vs `synchronisée note`

### Rust — esquisse de structures
```rust
struct Grain { pos: f64, step: f64, len: u32, age: u32, pan: f32, gain: f32, win: WindowKind }
struct GranularOsc {
    source: Arc<SampleBuffer>,   // partagé, lecture seule
    grains: Vec<Grain>,          // pool pré-alloué, grains actifs marqués
    scheduler_phase: f64,
    params: GranularParams,      // modulables via la matrice
    rng: SmallRng,
}
```
- `SampleBuffer` : échantillons `f32`, mono/stéréo, SR d'origine, boucle optionnelle.
- **Pas d'allocation** pendant le rendu : pool de grains fixe, on recycle.
- Interpolation : au moins linéaire, idéalement Catmull-Rom (cubique) pour le pitch.

### Tests
- Grain unique à pitch 0 reproduit la source (aux fenêtres près).
- Octave = pas de lecture ×2 ; densité ↑ = plus de grains actifs simultanés.
- Aucune alloc dans la boucle (vérifier via un compteur/allocateur de test).
- Rendu déterministe avec `rng` seedé (pour les tests `rendre_presets`).

---

## 3. LOT B — Oscillateur / resynthèse spectrale (FFT)

**But** : représenter un son dans le domaine fréquentiel (FFT), permettre de le
re-synthétiser et de le modifier spectralement (filtrage spectral, gel, morphing).

### Principe (phase vocoder / resynthèse FFT standard)
- **Analyse** : STFT de l'échantillon source par trames (taille FFT 256/512/
  1024/2048, fenêtre Hann, chevauchement 4×). On stocke magnitude + phase par bin.
- **Synthèse** : IFFT + overlap-add. Pour le time-stretch, on avance l'index de
  trame indépendamment du temps de sortie, avec **propagation de phase**
  (accumulation de la phase à partir de la fréquence instantanée par bin) pour
  éviter l'effet « métallique ».
- **Traitements spectraux** possibles :
  - *Filtre spectral* : gain par bin selon une courbe dessinée.
  - *Gel (freeze)* : on fige une trame et on la ré-émet en boucle.
  - *Blur* : lissage temporel des magnitudes entre trames.
  - *Morph* : interpolation magnitude/phase entre deux sources.

### Dépendance FFT
- Utiliser `rustfft` (bien établi, pur Rust). Pré-planifier les tailles de FFT.
- Fenêtres pré-calculées ; buffers de travail réutilisés (scratch) hors boucle.

### Rust — esquisse
```rust
struct SpectralFrame { mag: Vec<f32>, phase: Vec<f32> }           // len = fft/2+1
struct SpectralModel { frames: Vec<SpectralFrame>, fft_size: usize, hop: usize }
struct SpectralOsc {
    model: Arc<SpectralModel>,
    read_pos: f64,          // index de trame flottant
    last_phase: Vec<f32>,   // accumulateur de phase pour la synthèse
    ifft: Arc<dyn Fft<f32>>,
    overlap: Vec<f32>,      // tampon overlap-add
    params: SpectralParams,
}
```

### Paramètres exposés
- `position`/`vitesse` de lecture de trames, `freeze`, `blur`, `pente spectrale`,
  `formant` (décalage d'enveloppe spectrale), `pitch` (via rééchantillonnage des
  bins ou resynthèse additive), `fft_size`, `morph` (si 2 sources).

### Tests
- Aller-retour analyse→synthèse sans modif ≈ source (erreur RMS sous un seuil).
- Time-stretch ×2 conserve la hauteur ; pitch-shift conserve la durée.
- `freeze` produit une sortie stationnaire.

---

## 4. LOT C — Matrice de modulation étendue

Forge a déjà une matrice (v1). Étendre proprement :
- **Sources** : 4 env, 8 LFO, 8 macros, vélocité, note/clé, aftertouch/mod wheel,
  aléatoire par note, sortie audio (enveloppe suiveuse) optionnelle.
- **Destinations** : tout paramètre continu des oscillateurs (dont les nouveaux
  params granulaires et spectraux), filtres, ampli, FX, et **autres modulateurs**
  (p. ex. LFO → profondeur d'un autre LFO).
- Modèle : liste de `ModRoute { source, dest, depth, via (opt. macro) }`.
  `depth` bipolaire. Résolution par ID stable de destination (string ou enum) pour
  rester sérialisable et migrable.
- **Important** : les destinations nouvelles doivent s'enregistrer via le même
  mécanisme `AutoTarget` déjà utilisé côté séquenceur, pour rester automatisables.

Tests : une route LFO→pitch module bien le pitch ; depth 0 = inerte ; migration
d'un ancien preset conserve les routes existantes.

---

## 5. LOT D — Effets (qualité)

Compléter/raffiner la banque d'effets (insert par piste + FX de voix/global déjà
en place : Dist, Bitcrush, HP, LP, EQ 3 bandes, Chorus, Comp). Ajouts v2 utiles :
- **Reverb** (algorithmique : réseau de delays type FDN, ou Freeverb amélioré).
- **Delay** avec sync tempo, feedback filtré, ping-pong.
- **Chorus/Flanger/Phaser** à base de lignes de delay modulées / all-pass.
- **Distorsion** multi-modes (tanh, foldback, waveshaper à table) avec
  **oversampling** (×2/×4, FIR polyphase) pour limiter l'aliasing.
- **Convolve** (roadmap) : convolution par partitions (uniform-partitioned) avec
  `rustfft` pour les IR longues — gros lot, à cadrer séparément.

Chaque effet : traitement par blocs, paramètres lissés, bypass propre, et un test
de cohérence (gain unité quand neutre, pas de NaN/inf).

### Niveau attendu et méthode pour ce lot
Fayçal veut des effets de niveau synthé professionnel, très détaillés. Avant de
coder, **concevoir le lot toi-même** à partir des références ci-dessous et
présenter à Fayçal, **effet par effet** : l'algorithme choisi (et pourquoi), la
liste complète des paramètres avec plages et courbes, les modes/variantes, le
traitement anti-aliasing, l'impact CPU, et les tests. Il valide effet par effet.

### Références (techniques publiques)
- Will Pirkle, *Designing Audio Effect Plugins in C++* : delay, chorus, flanger,
  phaser, reverb, dynamique, filtres (algorithmes + code).
- Udo Zölzer (dir.), *DAFX – Digital Audio Effects* : référence académique.
- Julius O. Smith, livres en ligne (ccrma.stanford.edu/~jos) : filtres, lignes de
  délai, reverbs, phase vocoder.
- Jon Dattorro, *Effect Design, Part 1 & 2* (JAES 1997) : reverb plate, chorus.
- Vadim Zavalishin, *The Art of VA Filter Design* : filtres analogiques modélisés
  (TPT/ZDF), utiles pour les filtres et distorsions filtrées.
- Manuels utilisateur publics de synthés et plugins du marché : à utiliser comme
  cahier des charges fonctionnel (types d'effets, paramètres attendus).
  Jamais de code décompilé ni de binaire tiers.

---

## 6. Intégration UI (egui) et données

- Un onglet/section par mode d'oscillateur, pensé pour **≤1180 px**. Réutiliser le
  style d'onglets existant.
- **Lecture de wavetables de l'utilisateur** : conserver le support v1 (WAV
  float32, 2048/frame, chunk `clm`) en **lecture seule**, inchangé.
- **Sérialisation** : étendre le format de preset acaFly (ajouter les sections
  granulaire/spectral avec valeurs par défaut), versionné, **migration ascendante**
  des presets v1. Ne jamais casser un preset existant.
- **Caches** : les modèles spectraux (FFT pré-analysée) et les `SampleBuffer`
  sont lourds → `Arc` partagé, calcul à l'import (hors boucle audio), éventuel
  cache disque dans `Musique\acaFly Studio\Library`.

---

## 6bis. LOT QUALITÉ AUDIO (prioritaire) — anti-aliasing & propreté du signal

C'est le vrai levier de « qualité sonore » d'un synthé. Techniques DSP standard,
publiques, à appliquer transversalement :

- **Wavetable band-limitée (mip-maps)** : pour chaque wavetable, pré-calculer une
  pile de versions filtrées passe-bas, une « octave » par niveau. À la lecture,
  choisir le niveau selon la fréquence de la note pour qu'aucune harmonique ne
  dépasse Nyquist → fini l'aliasing dans les aigus. Pré-calcul à l'import (FFT :
  couper les bins au-dessus de la limite, IFFT), caché en `Arc`.
- **Oversampling des non-linéarités** : distorsion, waveshaping, foldback, sync,
  FM → traiter en ×2 ou ×4 (upsample FIR polyphase → non-linéarité → filtre →
  décimation). Ne suréchantillonner que les étages non-linéaires, pas tout.
- **Interpolation haute qualité** : remplacer l'interpolation linéaire par
  **Catmull-Rom / Hermite cubique** (voire sinc tronqué) pour le pitch, la lecture
  de samples et les grains. Gros gain sur les transpositions importantes.
- **Enveloppes & ramps** : lissage exponentiel des paramètres modulés, pas de saut
  d'échantillon (anti-clics). Enveloppes au moins par sous-blocs.
- **Hygiène numérique** : traiter les **denormals** (flush-to-zero, ou DAZ/FTZ),
  retirer le **DC offset** (filtre passe-haut ~5–20 Hz en sortie), et **dither**
  léger (TPDF) à la réduction de bits lors de l'export WAV.
- **Mesure** : ajouter un test qui rend un sweep/une note tenue et vérifie le
  **plancher d'aliasing** (FFT du rendu : énergie hors-harmoniques sous un seuil),
  avant/après chaque optimisation. C'est la preuve chiffrée du gain.

À faire **en premier** (ou en parallèle du Lot A) : ça améliore immédiatement
l'existant v1 sans nouvelle grosse brique fonctionnelle.

## 7. Méthode de travail attendue

1. **Avant chaque lot** : présenter à Fayçal le plan précis (structs, params,
   intégration, impact UI, risques) et **attendre son accord**. Ne pas enchaîner
   plusieurs lots d'un coup.
2. Implémenter **petit, testé** : viser le style existant (tests ignorés
   pilotables par variables d'env comme `ACAFLY_RENDER`, `rendre_presets`).
3. Rendre audible vite : fournir un preset de démo par lot (granulaire, spectral)
   pour écoute A/B dans `Musique\acaFly Studio\Exports`.
4. `cargo build --release` (jobs=4) + lancer la suite de tests à chaque lot ;
   rapporter le nombre de tests et tout échec tel quel.
5. Respecter LF, largeur UI, glyphes, non-régression v1.

## 8. Ordre recommandé
A (granulaire) → C (matrice étendue, pour moduler le granulaire) → B (spectral)
→ D (effets/oversampling) → Convolve (lot dédié). Chacun validé avant le suivant.

## 9. Pièges connus
- Pas d'allocation ni de verrou dans la boucle audio `cpal` (xruns).
- Lissage de tous les paramètres modulés (sinon clics).
- Anti-aliasing : oversampler les non-linéarités ; attention au pitch-up des
  grains/samples (interpolation + éventuel filtrage).
- Déterminisme des rendus de test : RNG seedé, pas d'horloge réelle.
- Migration de preset testée dans les deux sens avant de livrer.
