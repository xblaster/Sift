# Spec Delta

## Purpose

Aider l'utilisateur à repérer ses vacances dans la photothèque en proposant des périodes passées loin du
domicile, sans jamais ranger, mélanger ni déplacer une photo sans évènement déclaré.

## ADDED Requirements

### Requirement: Proposition de périodes de vacances
Le système DOIT (MUST) fournir une commande `sift suggest-events <destination>` qui repère les suites d'au moins deux jours consécutifs où les photos géolocalisées sont majoritairement à plus d'une distance donnée du domicile (50 km par défaut).

#### Scenario: Séjour détecté
- **WHEN** la photothèque contient des photos prises à 600 km du domicile du 12 au 26 juillet 2025
- **THEN** le système propose une période du 12 au 26 juillet 2025

#### Scenario: Excursion d'une journée
- **WHEN** les photos ne sont loin du domicile qu'un seul jour
- **THEN** aucune période n'est proposée

#### Scenario: Jour sans photo géolocalisée au milieu d'un séjour
- **WHEN** un séjour loin du domicile contient un jour sans aucune photo géolocalisée, encadré par des jours loin du domicile
- **THEN** la période proposée couvre ce jour

### Requirement: Référence du domicile
Le système DOIT (MUST) prendre comme domicile la position déclarée dans le profil privé. Sans position déclarée, il MUST utiliser le lieu dominant des photos des 60 jours précédents.

#### Scenario: Domicile déclaré
- **WHEN** le profil déclare une position de domicile
- **THEN** les distances sont calculées depuis cette position

#### Scenario: Domicile non déclaré
- **WHEN** le profil ne déclare pas de domicile
- **THEN** les distances sont calculées depuis le lieu dominant des 60 jours précédents et le résumé le signale

### Requirement: Sortie prête à déclarer
Le système DOIT (MUST) afficher chaque proposition sous forme d'entrée `evenements.toml` (nom proposé d'après le lieu dominant, début, fin), avec le nombre de photos par personne, et n'écrire dans aucun fichier.

#### Scenario: Format de sortie
- **WHEN** une période est proposée
- **THEN** le système affiche une entrée `[[evenement]]` avec `nom`, `du` et `au`, copiable telle quelle

#### Scenario: Période déjà déclarée
- **WHEN** une période détectée recouvre un évènement déjà déclaré
- **THEN** elle n'est pas proposée

#### Scenario: Aucun effet sur les fichiers
- **WHEN** `sift suggest-events` s'exécute
- **THEN** aucun fichier de la photothèque, ni l'index, ni `evenements.toml` n'est modifié
