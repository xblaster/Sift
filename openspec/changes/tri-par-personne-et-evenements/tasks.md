# Tasks

## 1. Base et dépendances

- [ ] 1.1 Partir de la branche `wip/2026-08-pixel-prefixe-geo`, ajouter la dépendance `toml` et vérifier que `cargo build` et `cargo test` passent
- [ ] 1.2 Faire le point avec `implement-organize-feature` (tâches restantes, deltas sur les mêmes specs) et noter dans ce fichier l'ordre d'archivage retenu

## 2. Profil privé et attribution des sources

- [ ] 2.1 Lire `sift.toml` (sources, personne, préfixe, suffixe, filtre, domicile facultatif) avec erreurs nommées pour une source incomplète ; tests unitaires profil valide, invalide et source absente
- [ ] 2.2 Ajouter `sift.example.toml` fictif et une section README « Profil » ; vérifier par grep que ni le dépôt ni les tests ne contiennent de chemin ou de nom réel
- [ ] 2.3 Commande `sift import <destination> [--dry-run] [--with-clustering]` qui enchaîne les sources du profil avec résumé par source ; test d'intégration sur deux sources temporaires
- [ ] 2.4 Test garantissant qu'une source est identique (liste et empreintes) avant et après un import réel

## 3. Date-heure et placement

- [ ] 3.1 Passer `FileRecord.date` en date-heure (EXIF, nom `AAAAMMJJ_HHMMSS`, mtime) ; tests sur photo, vidéo et nom sans heure
- [ ] 3.2 Fonction pure de placement (évènement, puis personne `AAAA/MM/<Personne>/`, puis `AAAA/MM/JJ/`) ; tests table couvrant chaque scénario de `chronological-organization` et `event-organization`
- [ ] 3.3 Brancher l'import et `organize` sur cette fonction ; vérifier que `cargo test` passe et que `organize` sans profil range toujours en `AAAA/MM/JJ/`

## 4. Amorçage de l'index

- [ ] 4.1 Commande `sift index-existing <destination>` (ignore les dossiers cachés et les fichiers de Sift, reprise par tampons taille + mtime) ; test d'interruption puis reprise
- [ ] 4.2 Refus d'importer vers une destination non vide sans index, avec message indiquant la commande ; test
- [ ] 4.3 Test : un fichier déjà rangé sous un autre nom et dans un autre dossier n'est pas recopié après amorçage

## 5. Évènements déclarés

- [ ] 5.1 Lire `evenements.toml` (nom, du, au, marge en heures) et rejeter chevauchements et entrées incomplètes ; tests unitaires
- [ ] 5.2 Ranger les photos d'un évènement dans `AAAA/AAAA-MM <Nom>/` avec le préfixe conservé ; tests deux personnes, hors évènement, à cheval sur deux mois et marge
- [ ] 5.3 Clustering limité aux évènements : sous-dossiers seulement à partir de deux lieux, point isolé vers la ville la plus proche, sans GPS vers le lieu dominant du jour ; tests des scénarios `geographic-clustering`

## 6. Déplacement a posteriori, journal et retour arrière

- [ ] 6.1 Journal TSV `.sift/journal-*.tsv` écrit avant chaque renommage ; test qu'une interruption laisse un journal cohérent
- [ ] 6.2 Recalcul du placement des fichiers déjà indexés et déplacement par renommage, limité au motif `AAAA/MM/<Personne>/` d'une personne du profil ; `--dry-run` liste sans déplacer ; tests
- [ ] 6.3 Commande `sift undo <journal>` avec contrôle d'empreinte et mise à jour de l'index ; tests annulation complète et fichier modifié laissé en place
- [ ] 6.4 Entrée retirée de `evenements.toml` : aucun déplacement, dossier signalé ; test

## 7. Détection des vacances

- [ ] 7.1 Commande `sift suggest-events <destination>` : distance médiane par jour, seuil 50 km, trou d'un jour comblé, au moins deux jours ; tests séjour, excursion d'un jour et trou
- [ ] 7.2 Domicile du profil, sinon lieu dominant des 60 jours précédents (signalé) ; tests des deux cas
- [ ] 7.3 Sortie au format `[[evenement]]` avec nombre de photos par personne, périodes déjà déclarées exclues ; test qu'aucun fichier n'est modifié

## 8. Documentation et intégration

- [ ] 8.1 README : `import`, `index-existing`, évènements, `suggest-events`, `undo`, changement de comportement du clustering et attribution GeoNames CC-BY 4.0 ; vérifier que chaque commande documentée s'exécute
- [ ] 8.2 Répétition sur une copie réduite de la photothèque (quelques mois, deux personnes, un évènement) : amorçage, import simulé puis réel, évènement déclaré après coup, `undo` ; consigner les chiffres

## Workflow follow-up

- Purge des copies numérotées de l'ancien outil : opération séparée, simulation puis validation explicite, avant le premier import réel.
- Mise en service sur la vraie photothèque selon le plan de migration du design, avec validation humaine entre la simulation et l'import réel.
- Archiver le change après réconciliation avec `implement-organize-feature`.
