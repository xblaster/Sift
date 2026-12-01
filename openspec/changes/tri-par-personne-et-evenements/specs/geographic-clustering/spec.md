# Spec Delta

## MODIFIED Requirements

### Requirement: Regroupement spatial via DBSCAN
Le système DOIT (MUST) identifier des clusters de photos prises dans une même zone géographique en utilisant l'algorithme DBSCAN, uniquement parmi les photos d'un même évènement déclaré, lorsque le flag `--with-clustering` est actif. Hors évènement, aucun regroupement spatial n'est appliqué.

#### Scenario: Clustering désactivé (comportement par défaut)
- **WHEN** la commande `organize` ou `import` est exécutée sans le flag `--with-clustering`
- **THEN** le système ignore le clustering spatial, y compris dans les évènements

#### Scenario: Photo hors évènement avec clustering activé
- **WHEN** `--with-clustering` est actif et une photo géolocalisée n'appartient à aucun évènement
- **THEN** le système la range sans sous-dossier de lieu

#### Scenario: Clustering activé lors de organize
- **WHEN** `--with-clustering` est actif et les photos d'un évènement contiennent des coordonnées GPS
- **THEN** le système identifie les clusters de ces photos dans un rayon de 1km (ε ≈ 1km, MinPts = 3-5)

#### Scenario: Identification d'un cluster dans organize
- **WHEN** un groupe de plus de 3 photos d'un même évènement est détecté dans un rayon de 1km
- **THEN** ces photos sont marquées comme appartenant à un même cluster géographique

#### Scenario: Photos sans GPS lors du clustering
- **WHEN** une photo ou une vidéo d'un évènement manque de coordonnées GPS
- **THEN** le système lui attribue le lieu dominant des photos de l'évènement prises le même jour, et à défaut la range à la racine du dossier de l'évènement

### Requirement: Reverse Geocoding Offline
Le système DOIT (MUST) attribuer un nom de lieu à chaque cluster en utilisant une base de données GeoNames locale embarquée, et créer un sous-dossier par lieu dans le dossier de l'évènement uniquement quand l'évènement couvre au moins deux lieux distincts.

#### Scenario: Nommage de dossier par lieu lors de organize
- **WHEN** les photos de l'évènement « Road trip » (début en août 2025) forment des clusters près de "Lyon" et de "Grenoble"
- **THEN** les sous-dossiers `2025/2025-08 Road trip/Lyon/` et `2025/2025-08 Road trip/Grenoble/` sont créés

#### Scenario: Évènement en un seul lieu
- **WHEN** toutes les photos géolocalisées d'un évènement sont rattachées au même lieu
- **THEN** aucun sous-dossier de lieu n'est créé et les photos restent à la racine du dossier de l'évènement

#### Scenario: Point isolé hors cluster
- **WHEN** une photo géolocalisée d'un évènement n'appartient à aucun cluster
- **THEN** le système lui attribue la ville connue la plus proche

#### Scenario: Reverse geocoding échoue, utilisation de coordonnées
- **WHEN** le reverse geocoding ne peut pas identifier le nom de la ville
- **THEN** le système utilise les coordonnées GPS (lat/lon) ou un identifiant générique pour le sous-dossier

#### Scenario: Cohérence des noms de lieux à travers les exécutions
- **WHEN** la commande est exécutée plusieurs fois avec les mêmes évènements
- **THEN** les mêmes clusters sont nommés de manière cohérente, assurant l'idempotence
