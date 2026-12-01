# Design

## Context

- Base de départ : branche `wip/2026-08-pixel-prefixe-geo`. Le filtre Pixel, `--prefix`/`--suffix`, les
  vidéos, la déduplication par contenu dans le dossier de destination et la base GeoNames `cities15000`
  embarquée y existent déjà, sans spec.
- `organize` traite une source à la fois. L'import multi-sources vit aujourd'hui dans un script personnel,
  hors dépôt.
- L'index (`.sift_index.bin`, bincode) associe une empreinte Blake3 à un chemin et garde un tampon
  taille + mtime par chemin. Il ne connaît que les fichiers que Sift a lui-même rangés.
- La photothèque visée existe déjà (plusieurs milliers de fichiers, rangés `AAAA/MM/<Personne>/` par un
  ancien outil) et elle est synchronisée dans les deux sens avec un stockage cloud. Ce qui y est écrit,
  déplacé ou supprimé se propage.
- Le dépôt est **public** : aucune donnée personnelle (noms, chemins, comptes, position du domicile) dans
  le code, les tests, les exemples ou ces artefacts.

## Goals / Non-Goals

**Goals:**
- Un seul fichier de profil privé décrit toute la photothèque. Le script personnel disparaît.
- Un import sur la photothèque existante ne recopie rien de ce qui y est déjà.
- Tout déplacement est simulable, journalisé et réversible.

**Non-Goals:**
- Purger les copies numérotées (`_1`) laissées par l'ancien outil : c'est une opération ponctuelle
  séparée, faite avant le premier import.
- Réorganiser directement dans le stockage cloud (branche OneDrive par API Graph, non retenue).
- Ranger automatiquement les vacances détectées : la détection ne fait que proposer.
- Détecter des évènements autres que les séjours loin du domicile (anniversaires, fêtes).

## Decisions

### D1. Deux fichiers TOML à la racine de la destination
- `sift.toml` (profil : sources, personnes, préfixes, filtres, domicile facultatif) et `evenements.toml`.
- Ils sont à côté de la photothèque, donc privés, sauvegardés et synchronisés avec elle. L'utilisateur les
  modifie à la main. Le dépôt ne contient qu'un `sift.example.toml` fictif.
- Un `chemin` relatif est résolu depuis la racine de la photothèque. Les sources voisines de la
  photothèque (`../Pellicule A`) se décrivent ainsi une seule fois, que Sift tourne sur le poste
  (partage réseau) ou sur le NAS (disque local) : c'est ce qui permet de comparer les deux au
  pré-bench avec le même profil, donc la même empreinte.
- Pourquoi TOML : lisible, commentable, dates natives (`du = 2025-07-12`). Une nouvelle dépendance, `toml`.
- Écarté : options CLI répétées (trop longues, données perso dans l'historique du shell) ; un seul
  fichier (les évènements changent souvent, le profil rarement).

```toml
# sift.toml (exemple fictif)
[domicile]            # facultatif, sert à suggest-events
lat = 48.85
lon = 2.35

[[source]]
chemin   = "/mnt/telephones/alice/Pellicule"
personne = "Alice"
prefixe  = "A_"
filtre   = "pixel"     # facultatif
```

### D2. Placement : une seule fonction de décision
Pour chaque photo : un évènement couvre sa date ? Alors dossier de l'évènement, plus lieu si clustering
actif et au moins deux lieux. Sinon personne connue ? Alors `AAAA/MM/<Personne>/`. Sinon `AAAA/MM/JJ/`.
Cette fonction pure prend (date, personne, lieu, évènements) et renvoie un chemin relatif. Elle est testée
seule, et l'import comme le déplacement a posteriori l'utilisent.

### D3. Date et heure pour les bornes d'évènement
La marge horaire impose de garder l'heure : `FileRecord.date` devient une date-heure (EXIF
`DateTimeOriginal`, nom de fichier `AAAAMMJJ_HHMMSS`, sinon mtime). Le classement par mois n'utilise que la
partie date. L'heure EXIF est l'heure locale de l'appareil, ce qui suffit pour des bornes en jours locaux.

### D4. Amorçage de l'index : commande dédiée et garde
- `sift index-existing` parcourt la destination (sans les dossiers cachés et les fichiers de Sift), calcule
  les empreintes et enregistre empreinte → chemin réel, avec les tampons pour la reprise.
- L'import refuse une destination non vide sans index.
- La déduplication se fait alors par l'index sur toute la photothèque. Le balayage du dossier de
  destination ajouté sur la branche WIP devient un filet de sécurité.
- Pour une grosse photothèque sur NAS, lancer l'amorçage sur le NAS lui-même évite de tout relire en SMB.
- Écarté : amorcer implicitement au premier import (coût caché de plusieurs heures, et un oubli de
  destination indexerait le mauvais dossier).

### D5. Déplacement a posteriori par l'index
- À chaque import, après le chargement des évènements, les entrées de l'index dont le chemin actuel ne
  correspond plus au placement calculé (D2) sont déplacées.
- Le placement d'un fichier déjà rangé se recalcule à partir des métadonnées du fichier rangé : la date
  vient de l'EXIF, la personne du dossier `AAAA/MM/<Personne>/` où il se trouve.
- Le déplacement est un renommage dans le même volume : pas de copie, et une seule opération à propager
  par la synchro cloud.
- Écarté : recopier puis supprimer (double trafic de synchro, fenêtre où le fichier existe en double).

### D6. Journal TSV horodaté et `sift undo`
- `.sift/journal-AAAAMMJJ-HHMMSS.tsv` reçoit une ligne par déplacement (avant, après, empreinte), écrite
  **avant** le renommage et validée après.
- `sift undo` relit le journal à l'envers et vérifie l'empreinte avant de remettre chaque fichier en place.
- Pourquoi TSV : lisible et réparable à la main en cas de problème.

### D7. Détection des vacances
- On prend les photos géolocalisées de la photothèque et on calcule, pour chaque jour, la distance médiane
  au domicile.
- Un jour compte comme « loin » au-delà de 50 km. Un trou d'un jour sans GPS entre deux jours loin est
  comblé. On garde les suites d'au moins deux jours.
- Le nom proposé est le lieu dominant (GeoNames) ; le mois figure déjà dans le dossier `AAAA-MM <Nom>`. La sortie est du TOML, rien n'est écrit.
- Domicile : position du profil, sinon lieu dominant des 60 jours précédents. La seconde option sert de
  repli, car elle se trompe après un déménagement ou de longues vacances.

### D8. Pré-bench : mesurer avant le grand lancement
- Les sources et la photothèque sont jointes par le réseau. Un import complet dure des heures et sa
  synchro cloud se propage : on mesure d'abord sur un échantillon.
- `sift bench` tire un échantillon réparti (dossiers et dates, graine fixe pour pouvoir rejouer), puis
  mesure le listage, la lecture EXIF de 128 Ko, le hachage complet et l'écriture. L'écriture se fait dans
  `.sift/bench-tmp/`, environ 50 Mo, supprimés à la fin.
- Le nombre total de fichiers vient d'un listage complet, qui ne lit que les métadonnées. L'extrapolation
  donne la durée et le volume ; les doublons et les filtrés viennent de l'échantillon (l'index est
  consulté, pas modifié).
- Le rapport `.sift/bench-AAAAMMJJ-HHMMSS.txt` contient une empreinte du profil. La garde de `import`
  et `index-existing` lit le dernier rapport et vérifie l'âge (moins de 7 jours), l'empreinte du profil
  et le verdict.
- **Où lancer** : le même binaire tourne sur le poste (via SMB) ou sur le NAS (x86_64, Linux, binaire
  statique musl, accès disque local). Le pré-bench se lance aux deux endroits et les chiffres décident
  où tourne le grand lancement.
- Écarté : bench intégré au `--dry-run` (il listerait tout sans mesurer les débits) ; pas de garde
  (rien n'empêche alors de lancer 9 000 copies sur un profil faux).

### D9. `organize` garde son comportement, `import` est l'entrée principale
`organize <source> <destination>` reste utilisable seul (sans personne, donc `AAAA/MM/JJ/`). `import` lit
le profil et appelle le même pipeline pour chaque source. Le clustering global de `organize` est
remplacé par le clustering par évènement (BREAKING, voir la proposition).

## Risks / Trade-offs

- [Un déplacement massif se propage au stockage cloud] → `--dry-run` qui affiche le nombre et la liste des
  déplacements, journal avant chaque renommage, `sift undo` ; premier essai réel sur un seul évènement.
- [La personne d'un fichier déjà rangé se déduit de son dossier] → seulement pour le motif
  `AAAA/MM/<Personne>/` d'une personne connue du profil ; tout autre emplacement (dossiers manuels) n'est
  jamais déplacé et est signalé.
- [Dossiers rangés à la main dans la photothèque] → l'amorçage les indexe, donc leurs photos ne sont pas
  réimportées. Le déplacement a posteriori ne les touche pas (voir ci-dessus).
- [Binaire plus lourd avec `cities15000` embarqué, environ 8 Mo] → acceptable pour un binaire unique ;
  la source GeoNames (CC-BY 4.0) est citée dans le README.
- [Le change `implement-organize-feature` modifie les mêmes specs] → le finir ou le réconcilier avant
  d'archiver celui-ci, sinon l'archive écrasera ses deltas.

## Migration Plan

1. Purge ponctuelle des copies numérotées, hors de ce change : inventaire, validation, puis suppression.
2. Écrire `sift.toml` et `evenements.toml` dans la photothèque à partir du script personnel.
3. `sift bench` sur le poste et sur le NAS : comparer les débits, choisir où lancer, corriger tout
   contrôle ATTENTION ou BLOQUANT.
4. `sift index-existing` à l'endroit retenu.
5. `sift import --dry-run`, contrôle des chiffres face à l'estimation du pré-bench, puis `sift import`.
6. Déclarer un premier évènement, `--dry-run`, import réel, contrôle, puis `sift undo` pour essayer le
   retour arrière, et import à nouveau.
7. Supprimer le script personnel.

Retour arrière : `sift undo` pour les déplacements. Les copies faites par l'import se repèrent par
l'index et le journal d'import.

## Open Questions

- Seuils de détection (50 km, deux jours) : à régler sur la vraie photothèque, ce qui ne change ni les
  specs ni les tâches.
