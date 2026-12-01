# Spec Delta

## Purpose

Attribuer chaque photo importée à la personne dont elle provient, à partir d'un profil privé de
photothèque qui décrit les sources, sans qu'aucune donnée personnelle ne vive dans le dépôt.

## ADDED Requirements

### Requirement: Profil privé de photothèque
Le système DOIT (MUST) lire un profil de photothèque situé à la racine de la destination. Le profil liste des sources ; chaque source déclare un chemin, une personne (nom de dossier), un préfixe de nom facultatif et un filtre facultatif. Le profil MUST rester hors du dépôt de code.

#### Scenario: Profil valide
- **WHEN** la destination contient un profil déclarant deux sources, chacune avec un chemin et une personne
- **THEN** le système charge les deux sources avec leur personne, leur préfixe et leur filtre

#### Scenario: Profil invalide
- **WHEN** une source du profil n'a pas de chemin ou pas de personne
- **THEN** le système refuse de démarrer et indique la source fautive, sans traiter aucun fichier

#### Scenario: Chemin relatif à la photothèque
- **WHEN** une source déclare `chemin = "../telephones/alice"` dans le profil de `/photos`
- **THEN** le système lit la source `/telephones/alice`, et le même profil fonctionne quel que soit l'endroit d'où la photothèque est montée

#### Scenario: Source absente
- **WHEN** le chemin d'une source n'existe pas au moment de l'import
- **THEN** le système signale la source manquante, l'ignore et traite les autres sources

### Requirement: Import de toutes les sources du profil
Le système DOIT (MUST) fournir une commande `sift import <destination>` qui traite toutes les sources du profil dans l'ordre déclaré, chacune avec sa personne, son préfixe et son filtre. L'option `--dry-run` MUST n'écrire, ne déplacer et ne supprimer aucun fichier.

#### Scenario: Import complet
- **WHEN** l'utilisateur exécute `sift import /photos` avec un profil de trois sources
- **THEN** les photos des trois sources sont rangées et un résumé par source est affiché

#### Scenario: Simulation
- **WHEN** l'utilisateur exécute `sift import /photos --dry-run`
- **THEN** le système affiche la destination prévue de chaque photo sans modifier aucun fichier ni l'index

### Requirement: Les sources ne sont jamais modifiées
Le système MUST copier les photos depuis les sources sans jamais modifier, déplacer ni supprimer un fichier source.

#### Scenario: Import d'une source synchronisée
- **WHEN** une source est le miroir local d'un stockage cloud
- **THEN** après l'import, le contenu de la source est strictement identique à ce qu'il était avant

### Requirement: Préfixe et suffixe d'origine
Le système DOIT (MUST) ajouter au nom de fichier de destination le préfixe (et le suffixe, avant l'extension) de la source, sauf si le nom les porte déjà.

#### Scenario: Ajout du préfixe
- **WHEN** une photo `PXL_20250103_144949967.jpg` vient d'une source de préfixe `A_`
- **THEN** elle est rangée sous le nom `A_PXL_20250103_144949967.jpg`

#### Scenario: Préfixe déjà présent
- **WHEN** le nom de la photo commence déjà par le préfixe de sa source
- **THEN** le préfixe n'est pas ajouté une seconde fois

### Requirement: Filtre appareil photo
Le système DOIT (MUST) permettre de ne retenir, pour une source, que les prises de vue de l'appareil photo du téléphone (nom `PXL_`/`MVIMG_` ou EXIF Make/Model d'un Google Pixel), en ignorant captures d'écran, montages et images reçues.

#### Scenario: Capture d'écran ignorée
- **WHEN** une source filtrée contient `Screenshot_20250101-101010.png`
- **THEN** le fichier est ignoré et compté comme « filtré » dans le résumé

#### Scenario: Photo de l'appareil retenue
- **WHEN** une source filtrée contient `PXL_20250101_101010123.jpg`
- **THEN** la photo est importée
