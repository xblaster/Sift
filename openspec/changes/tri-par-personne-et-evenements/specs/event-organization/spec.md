# Spec Delta

## Purpose

Ranger ensemble les photos de toutes les personnes pour des périodes déclarées (vacances, évènement précis),
avec un regroupement par lieu, tout en gardant la trace de l'auteur et la possibilité de revenir en arrière.

## ADDED Requirements

### Requirement: Déclaration des évènements
Le système DOIT (MUST) lire un fichier `evenements.toml` à la racine de la destination. Chaque entrée déclare un nom, une date de début et une date de fin incluses, et MAY déclarer une marge en heures. Sans fichier, aucun évènement n'existe.

#### Scenario: Fichier valide
- **WHEN** `evenements.toml` déclare `nom = "Vacances mer"`, `du = 2025-07-12`, `au = 2025-07-26`
- **THEN** le système connaît un évènement couvrant du 12 au 26 juillet 2025 inclus

#### Scenario: Évènements qui se chevauchent
- **WHEN** deux entrées ont des périodes qui se recouvrent
- **THEN** le système refuse de démarrer et nomme les deux entrées en conflit, sans traiter aucun fichier

#### Scenario: Entrée incomplète
- **WHEN** une entrée n'a pas de nom, de début ou de fin, ou que sa fin précède son début
- **THEN** le système refuse de démarrer et indique l'entrée fautive

### Requirement: Dossier d'évènement mélangé
Le système DOIT (MUST) ranger toute photo dont la date de prise de vue tombe dans un évènement dans `AAAA/AAAA-MM <Nom>/`, où `AAAA-MM` est le mois du début, quelle que soit la personne. Le préfixe d'origine MUST être conservé.

#### Scenario: Photos de deux personnes pendant un évènement
- **WHEN** une photo de la source préfixée `A_` et une de la source préfixée `B_` sont prises le 15/07/2025, dans l'évènement « Vacances mer »
- **THEN** les deux vont dans `2025/2025-07 Vacances mer/`, nommées `A_…` et `B_…`

#### Scenario: Photo hors évènement
- **WHEN** une photo est prise le 27/07/2025, après la fin de l'évènement
- **THEN** elle est rangée dans le dossier de sa personne, `2025/07/<Personne>/`

#### Scenario: Évènement à cheval sur deux mois
- **WHEN** un évènement va du 28/07/2025 au 03/08/2025 et une photo est prise le 02/08/2025
- **THEN** elle va dans `2025/2025-07 <Nom>/`

#### Scenario: Marge horaire
- **WHEN** un évènement finit le 26/07/2025 avec une marge de 6 heures et une photo est prise le 27/07/2025 à 03:00
- **THEN** la photo est rangée dans l'évènement

### Requirement: Évènement déclaré après coup
Le système DOIT (MUST), quand un évènement couvre des photos déjà rangées par personne, les déplacer vers le dossier de l'évènement au lieu de les recopier, et mettre l'index à jour.

#### Scenario: Déclaration a posteriori
- **WHEN** des photos du 15/07/2025 sont déjà dans `2025/07/<Personne>/` et que l'évènement « Vacances mer » est ajouté puis l'import relancé
- **THEN** ces photos sont déplacées dans `2025/2025-07 Vacances mer/` et n'existent plus qu'à cet endroit

#### Scenario: Simulation du déplacement
- **WHEN** l'import est relancé avec `--dry-run` après l'ajout de l'évènement
- **THEN** le système liste les déplacements prévus sans déplacer aucun fichier

### Requirement: Journal et retour arrière des déplacements
Le système DOIT (MUST) inscrire chaque déplacement (ancien chemin, nouveau chemin, empreinte) dans un journal horodaté à la racine de la destination, et fournir une commande qui annule un journal en remettant chaque fichier à son ancien chemin.

#### Scenario: Annulation
- **WHEN** l'utilisateur exécute `sift undo <journal>` après un déplacement vers un évènement
- **THEN** chaque fichier listé revient à son ancien chemin et l'index est remis à jour

#### Scenario: Fichier modifié depuis le déplacement
- **WHEN** un fichier du journal n'a plus l'empreinte enregistrée au moment de l'annulation
- **THEN** le système le laisse en place, le signale et continue avec les autres

### Requirement: Évènement retiré
Le système DOIT (MUST), quand une entrée est retirée de `evenements.toml`, laisser les photos dans le dossier de l'évènement tant que l'utilisateur n'annule pas le journal correspondant.

#### Scenario: Entrée supprimée
- **WHEN** l'entrée « Vacances mer » est retirée du fichier et l'import relancé
- **THEN** aucune photo n'est déplacée et le système signale un dossier d'évènement sans déclaration
