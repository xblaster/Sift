# Proposal

## Why

Une photothèque familiale alimentée par plusieurs téléphones doit dire **de qui vient chaque photo**. Le
classement `AAAA/MM/JJ/` actuel mélange tout le monde et ne correspond pas à l'arborescence déjà en place,
rangée par mois puis par personne : lancé tel quel, Sift recopierait des milliers de fichiers déjà rangés.
Le mélange des photos de tous et le regroupement par lieu n'ont de sens que pour des vacances ou un
évènement précis. Ces périodes doivent être déclarées par un humain, et Sift peut aider à les repérer.

## What Changes

- **Profil privé de photothèque** : un fichier à la racine de la destination décrit les sources, leur
  personne (nom du dossier), leur préfixe de nom et leur filtre (appareil photo seulement, par exemple).
  Une commande `sift import` traite toutes les sources du profil. Les données personnelles restent hors
  du dépôt et remplacent le script d'import maison.
- **Classement par personne** : une photo attribuée à une personne va dans `AAAA/MM/<Personne>/`, avec le
  préfixe de sa source. Sans attribution, le classement `AAAA/MM/JJ/` reste inchangé.
- **Évènements déclarés** : un fichier `evenements.toml` à la racine de la destination liste des périodes
  nommées. Toute photo dont la date tombe dans une période va dans `AAAA/AAAA-MM <Nom>/`, toutes personnes
  mélangées, avec un sous-dossier par lieu quand l'évènement couvre plusieurs lieux.
- **Évènement déclaré après coup** : les photos déjà rangées par personne dans la période sont
  **déplacées** vers le dossier de l'évènement. Chaque déplacement est inscrit dans un journal qui permet de
  revenir en arrière.
- **Détection des vacances (proposition seulement)** : `sift suggest-events` repère les périodes passées
  loin du domicile et affiche des entrées prêtes à copier dans `evenements.toml`. Rien n'est déplacé ni
  mélangé sans entrée déclarée.
- **Pré-bench avant le grand lancement** : `sift bench` mesure sur un échantillon les accès, le débit
  réseau (lecture, hachage, écriture) et le placement prévu, estime la durée et le volume, et rend un
  verdict. Un import ou un amorçage réel de plus de 1 000 fichiers est refusé sans pré-bench récent non
  bloquant.
- **Amorçage de l'index** : avant le premier import dans une photothèque existante, l'index est rempli avec
  l'empreinte de tous les fichiers déjà présents. Aucun fichier déjà rangé n'est recopié, même sous un
  autre nom ou dans un autre dossier.
- **BREAKING** : le clustering géographique n'est plus global. `--with-clustering` ne s'applique plus qu'à
  l'intérieur des évènements ; hors évènement, aucun sous-dossier de lieu n'est créé.

## Capabilities

### New Capabilities
- `source-attribution` : profil privé de photothèque, attribution de chaque photo à une personne,
  préfixe/suffixe de nom, filtre par appareil, commande `sift import`.
- `event-organization` : déclaration des évènements, dossier d'évènement mélangé, lieux à l'intérieur,
  déplacement des photos d'un évènement déclaré après coup, journal et retour arrière.
- `preflight-bench` : mesures sur échantillon, estimation du grand lancement, contrôles bloquants,
  aperçu du placement, rapport et garde avant un import réel volumineux.
- `vacation-detection` : repérage des périodes loin du domicile et proposition d'entrées d'évènement, sans
  effet sur les fichiers.

### Modified Capabilities
- `chronological-organization` : la structure devient `AAAA/MM/<Personne>/` quand la photo est attribuée ;
  `AAAA/MM/JJ/` reste le repli.
- `geographic-clustering` : le regroupement et les sous-dossiers de lieu ne s'appliquent qu'aux évènements ;
  une photo sans GPS prend le lieu dominant de son jour.
- `core-deduplication` : l'index s'amorce sur la photothèque existante et la détection de doublon se fait
  par contenu sur toute la photothèque, quel que soit le nom.

## Impact

- Code : `src/organize.rs`, `src/organization.rs`, `src/clustering.rs`, `src/index.rs`, `src/cli.rs`,
  `src/main.rs` ; nouveaux modules pour le profil, les évènements, le journal et la détection.
- Dépendance nouvelle : `toml` (lecture du profil et des évènements).
- Base de départ : branche `wip/2026-08-pixel-prefixe-geo` (filtre Pixel, préfixes, vidéos, GeoNames
  complet), dont le comportement n'est encore dans aucune spec.
- Le change en cours `implement-organize-feature` modifie les mêmes specs ; les deux doivent être
  réconciliés avant archivage.
- La photothèque cible est synchronisée avec un stockage cloud : un déplacement local se propage. Le
  journal et une simulation (`--dry-run`) sont obligatoires avant tout déplacement réel.
- Hors périmètre : la purge des copies numérotées héritées de l'ancien outil (opération ponctuelle
  séparée) ; la réorganisation directement dans le stockage cloud (branche OneDrive non retenue).
