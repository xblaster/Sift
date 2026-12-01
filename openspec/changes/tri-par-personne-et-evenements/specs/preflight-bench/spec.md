# Spec Delta

## Purpose

Mesurer et contrôler, sur un échantillon et sans rien modifier dans la photothèque, qu'un grand import ou un
amorçage d'index passera (accès, débit réseau, place, placement prévu) avant de le lancer en entier.

## ADDED Requirements

### Requirement: Pré-bench sur échantillon
Le système DOIT (MUST) fournir une commande `sift bench <destination>` qui, pour chaque source du profil et pour la destination, prend un échantillon réparti dans l'arborescence (200 fichiers par défaut) et mesure : temps de listage, lecture EXIF par fichier, débit de hachage complet et débit d'écriture.

#### Scenario: Mesures par source
- **WHEN** l'utilisateur exécute `sift bench /photos` avec un profil de trois sources
- **THEN** le système affiche, pour chaque source et pour la destination, les temps et débits mesurés sur l'échantillon

#### Scenario: Taille d'échantillon
- **WHEN** l'utilisateur exécute `sift bench /photos --echantillon 50`
- **THEN** chaque source est mesurée sur 50 fichiers au plus

### Requirement: Estimation du grand lancement
Le système DOIT (MUST) extrapoler à partir des mesures et du nombre total de fichiers : la durée estimée de l'amorçage d'index et de l'import, le nombre de fichiers et le volume à copier, et la part de doublons et de fichiers filtrés observée dans l'échantillon.

#### Scenario: Estimation affichée
- **WHEN** le pré-bench se termine
- **THEN** le système affiche une durée estimée pour `index-existing` et pour `import`, et le volume à copier

### Requirement: Contrôles bloquants
Le système DOIT (MUST) vérifier avant le grand lancement que les sources sont lisibles, que la destination est inscriptible, que la place libre dépasse le volume à copier avec 10 % de marge, que le profil et `evenements.toml` sont valides, et que la part de fichiers sans date fiable reste sous un seuil. Chaque contrôle donne un verdict OK, ATTENTION ou BLOQUANT.

#### Scenario: Place insuffisante
- **WHEN** la place libre de la destination est inférieure au volume estimé plus 10 %
- **THEN** le verdict global est BLOQUANT et le contrôle fautif est nommé

#### Scenario: Beaucoup de fichiers sans date
- **WHEN** plus de 5 % des fichiers de l'échantillon d'une source n'ont ni EXIF ni date dans le nom
- **THEN** le contrôle de cette source est en ATTENTION, avec des exemples de fichiers

### Requirement: Aperçu du placement
Le système DOIT (MUST) afficher, pour l'échantillon, la destination prévue de chaque fichier (personne, évènement, lieu) et la répartition par dossier cible, sans copier ni déplacer aucun fichier.

#### Scenario: Aperçu
- **WHEN** le pré-bench se termine
- **THEN** le système affiche la répartition de l'échantillon entre dossiers de personne, dossiers d'évènement et doublons

### Requirement: Le pré-bench ne modifie pas la photothèque
Le système MUST n'écrire, pendant le pré-bench, que dans un dossier temporaire de mesure qu'il supprime à la fin, et dans son rapport. Ni les sources, ni les photos, ni l'index ne sont modifiés. L'option `--sans-ecriture` MUST supprimer aussi le test d'écriture.

#### Scenario: Photothèque intacte
- **WHEN** `sift bench /photos` se termine
- **THEN** aucune photo, aucun fichier source et l'index ne sont modifiés, et le dossier temporaire de mesure n'existe plus

#### Scenario: Sans test d'écriture
- **WHEN** l'utilisateur exécute `sift bench /photos --sans-ecriture`
- **THEN** aucun fichier n'est écrit dans la destination, hormis le rapport

### Requirement: Rapport et garde du grand lancement
Le système DOIT (MUST) enregistrer chaque pré-bench dans un rapport horodaté à la racine de la destination. Un `import` ou `index-existing` réel portant sur plus de 1 000 fichiers MUST être refusé sans pré-bench non BLOQUANT de moins de 7 jours pour le même profil, sauf option `--sans-bench`.

#### Scenario: Grand lancement sans pré-bench
- **WHEN** l'utilisateur lance un import réel de 9 000 fichiers sans pré-bench récent
- **THEN** le système refuse et indique de lancer `sift bench`

#### Scenario: Pré-bench bloquant
- **WHEN** le dernier pré-bench a un verdict BLOQUANT
- **THEN** l'import réel est refusé et le contrôle bloquant est rappelé

#### Scenario: Petit import
- **WHEN** l'import réel porte sur 50 nouveaux fichiers
- **THEN** il s'exécute sans exiger de pré-bench

#### Scenario: Simulation toujours permise
- **WHEN** l'utilisateur lance `sift import --dry-run` sans pré-bench
- **THEN** la simulation s'exécute
