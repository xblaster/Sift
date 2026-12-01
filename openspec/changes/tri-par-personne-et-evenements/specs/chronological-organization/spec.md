# Spec Delta

## MODIFIED Requirements

### Requirement: Structure de dossiers chronologique
Le système DOIT (MUST) organiser les fichiers attribués à une personne dans une hiérarchie `/AAAA/MM/<Personne>/` lors de la commande `organize` ou `import`. Un fichier sans personne attribuée MUST être organisé dans `/AAAA/MM/JJ/`. Un fichier dont la date tombe dans un évènement déclaré suit la règle des évènements.

#### Scenario: Création de la structure cible dans organize
- **WHEN** une photo prise le 15 Octobre 2024 sans personne attribuée est traitée par la commande organize
- **THEN** le fichier est placé dans le répertoire `2024/10/15/` sur la destination

#### Scenario: Photo attribuée à une personne
- **WHEN** une photo prise le 15 Octobre 2024 provient d'une source dont la personne est `Alice`
- **THEN** le fichier est placé dans le répertoire `2024/10/Alice/` sur la destination

#### Scenario: Création des répertoires parents lors de organize
- **WHEN** la structure chronologique n'existe pas encore
- **THEN** le système crée les répertoires parents (années, mois, jours ou personne) au besoin

#### Scenario: Réutilisation de répertoires existants
- **WHEN** un fichier avec la même date et la même personne existe déjà (d'une exécution précédente)
- **THEN** le système place le nouveau fichier dans le même répertoire sans le supprimer
