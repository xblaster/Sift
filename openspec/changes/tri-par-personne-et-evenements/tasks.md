# Tasks

## 1. Base et dépendances

- [x] 1.1 Partir de la branche `wip/2026-08-pixel-prefixe-geo`, ajouter la dépendance `toml` et vérifier que `cargo build` et `cargo test` passent
- [x] 1.2 Faire le point avec `implement-organize-feature` (tâches restantes, deltas sur les mêmes specs) et noter dans ce fichier l'ordre d'archivage retenu

  Ordre retenu : archiver `implement-organize-feature` **d'abord** (ses deltas sont la base que ce change
  modifie), puis celui-ci. Ses tâches ouvertes 6.1 à 6.5, 7.2 et 12.5 (clustering global en
  `AAAA/MM/JJ/Lieu/`) sont rendues caduques par le clustering limité aux évènements : à cocher comme
  « remplacées par `tri-par-personne-et-evenements` » avant son archivage. Ses autres tâches ouvertes
  (réseau, tests de reprise, couverture, docs) restent indépendantes.

## 2. Profil privé et attribution des sources

- [x] 2.1 Lire `sift.toml` (sources, personne, préfixe, suffixe, filtre, domicile facultatif) avec erreurs nommées pour une source incomplète ; tests unitaires profil valide, invalide et source absente
- [x] 2.2 Ajouter `sift.example.toml` fictif et une section README « Profil » ; vérifier par grep que ni le dépôt ni les tests ne contiennent de chemin ou de nom réel
- [x] 2.3 Commande `sift import <destination> [--dry-run] [--with-clustering]` qui enchaîne les sources du profil avec résumé par source ; test d'intégration sur deux sources temporaires
- [x] 2.4 Test garantissant qu'une source est identique (liste et empreintes) avant et après un import réel

## 3. Date-heure et placement

- [x] 3.1 Passer `FileRecord.date` en date-heure (EXIF, nom `AAAAMMJJ_HHMMSS`, mtime) ; tests sur photo, vidéo et nom sans heure
- [x] 3.2 Fonction pure de placement (évènement, puis personne `AAAA/MM/<Personne>/`, puis `AAAA/MM/JJ/`) ; tests table couvrant chaque scénario de `chronological-organization` et `event-organization`
- [x] 3.3 Brancher l'import et `organize` sur cette fonction ; vérifier que `cargo test` passe et que `organize` sans profil range toujours en `AAAA/MM/JJ/`

## 4. Amorçage de l'index

- [x] 4.1 Commande `sift index-existing <destination>` (ignore les dossiers cachés et les fichiers de Sift, reprise par tampons taille + mtime) ; test d'interruption puis reprise
- [x] 4.2 Refus d'importer vers une destination non vide sans index, avec message indiquant la commande ; test
- [x] 4.3 Test : un fichier déjà rangé sous un autre nom et dans un autre dossier n'est pas recopié après amorçage

## 5. Évènements déclarés

- [x] 5.1 Lire `evenements.toml` (nom, du, au, marge en heures) et rejeter chevauchements et entrées incomplètes ; tests unitaires
- [x] 5.2 Ranger les photos d'un évènement dans `AAAA/AAAA-MM <Nom>/` avec le préfixe conservé ; tests deux personnes, hors évènement, à cheval sur deux mois et marge
- [x] 5.3 Clustering limité aux évènements : sous-dossiers seulement à partir de deux lieux, point isolé vers la ville la plus proche, sans GPS vers le lieu dominant du jour ; tests des scénarios `geographic-clustering`

## 6. Déplacement a posteriori, journal et retour arrière

- [x] 6.1 Journal TSV `.sift/journal-*.tsv` écrit avant chaque renommage ; test qu'une interruption laisse un journal cohérent
- [x] 6.2 Recalcul du placement des fichiers déjà indexés et déplacement par renommage, limité au motif `AAAA/MM/<Personne>/` d'une personne du profil ; `--dry-run` liste sans déplacer ; tests
- [x] 6.3 Commande `sift undo <journal>` avec contrôle d'empreinte et mise à jour de l'index ; tests annulation complète et fichier modifié laissé en place
- [x] 6.4 Entrée retirée de `evenements.toml` : aucun déplacement, dossier signalé ; test

## 7. Détection des vacances

- [x] 7.1 Commande `sift suggest-events <destination>` : distance médiane par jour, seuil 50 km, trou d'un jour comblé, au moins deux jours ; tests séjour, excursion d'un jour et trou
- [x] 7.2 Domicile du profil, sinon lieu dominant des 60 jours précédents (signalé) ; tests des deux cas
- [x] 7.3 Sortie au format `[[evenement]]` avec nombre de photos par personne, périodes déjà déclarées exclues ; test qu'aucun fichier n'est modifié

## 8. Pré-bench et garde du grand lancement

- [x] 8.1 Échantillonnage réparti à graine fixe et mesures (listage, EXIF, hachage, écriture dans `.sift/bench-tmp/` supprimé à la fin) ; test que la photothèque, les sources et l'index sont identiques avant et après, y compris avec `--sans-ecriture`
- [x] 8.2 Estimation (durées `index-existing` et `import`, volume, part de doublons et de filtrés) et contrôles OK/ATTENTION/BLOQUANT (accès, place +10 %, profil, évènements, fichiers sans date > 5 %) ; tests place insuffisante et source sans dates
- [x] 8.3 Aperçu du placement de l'échantillon (personne, évènement, lieu, doublon) ; test sur un jeu avec un évènement
- [x] 8.4 Rapport horodaté avec empreinte du profil, et garde sur `import`/`index-existing` réels de plus de 1 000 fichiers (moins de 7 jours, non BLOQUANT, même profil, `--sans-bench`) ; tests refus, petit import et `--dry-run` permis
- [x] 8.5 Cible de compilation Linux x86_64 statique (musl) pour lancer Sift sur le NAS ; vérifier que `sift bench --help` s'exécute sur le NAS

## 9. Documentation et intégration

- [x] 9.1 README : `import`, `index-existing`, `bench`, évènements, `suggest-events`, `undo`, changement de comportement du clustering et attribution GeoNames CC-BY 4.0 ; vérifier que chaque commande documentée s'exécute
- [x] 9.2 Répétition sur une copie réduite de la photothèque (quelques mois, deux personnes, un évènement) : pré-bench, amorçage, import simulé puis réel, évènement déclaré après coup, `undo` ; comparer durées réelles et estimées et consigner les chiffres

## 10. Chemins relatifs dans le profil

- [x] 10.1 Résoudre un `chemin` relatif depuis la racine de la photothèque ; test : profil `../src` chargé depuis deux montages différents de la même arborescence, et import réel lisant la source relative

### Répétition générale (9.2), 2026-12-01, sur le NAS (x86_64, binaire musl, cache vidé avant chaque mesure)

Copie réduite : photothèque de 530 fichiers (4,8 Go, un mois déjà rangé par personne), deux sources
copiées (992 fichiers / 10,7 Go avec filtre Pixel, dont 30 captures et montages ; 400 fichiers / 2,9 Go).

| Étape | Estimé (pré-bench) | Réel |
|---|---|---|
| `index-existing` | ~43 s | 34,6 s (530 fichiers, 2 doublons internes) |
| `import` (fichiers copiés) | ~818 fichiers / 7,4 Go | 818 copiés, 544 reconnus déjà présents, 30 filtrés |
| `import` (durée) | ~4 min | 2 min 37 |
| ré-import sans changement | — | 0,4 s, 0 copie |
| `suggest-events` | — | 10,6 s, 1 séjour de 2 jours proposé (GPS réel) |
| évènement déclaré après coup | `--dry-run` : 59 déplacements, aucun fichier touché | 59 déplacés en 7,4 s (2 sous-dossiers de lieu), noms et tailles inchangés |
| `undo` | — | 59 restaurés en 6,6 s, arborescence identique à l'avant |

- Le mois déjà rangé par l'ancien outil n'a produit **aucune** copie ni aucun fichier numéroté `_1`
  (0 avant, 0 après) : ses copies sont identiques aux sources.
- Garde : import réel de 1 362 fichiers sans rapport de bench refusé.
- Défauts trouvés et corrigés pendant la répétition :
  - panique de `dbscan` quand une photo sans GPS précède les photos géolocalisées (les `id`
    doivent être des positions) ; test de non-régression ajouté ;
  - estimation du volume à copier biaisée (budget de hachage consommé dans l'ordre alphabétique,
    donc sur une seule période) : 417 fichiers estimés pour 818 réels ; budget désormais réparti
    sur tout l'échantillon, 818 estimés pour 818 réels ; test ajouté ;
  - `undo` laissait le dossier d'évènement vide : les dossiers vidés sont maintenant supprimés.

## Workflow follow-up

- Purge des copies numérotées de l'ancien outil : opération séparée, simulation puis validation explicite, avant le premier import réel.
- Mise en service sur la vraie photothèque selon le plan de migration du design : pré-bench sur le poste et sur le NAS, validation humaine du rapport, simulation, validation humaine, puis import réel.
- Archiver le change après réconciliation avec `implement-organize-feature`.
