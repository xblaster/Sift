# Spec Delta

## ADDED Requirements

### Requirement: Amorçage de l'index sur une photothèque existante
Le système DOIT (MUST) fournir une commande `sift index-existing <destination>` qui calcule l'empreinte de tous les fichiers déjà présents dans la destination et les ajoute à l'index. Un import dans une destination non vide dont l'index est absent MUST être refusé tant que l'amorçage n'a pas été fait.

#### Scenario: Amorçage puis import
- **WHEN** la destination contient déjà `2025/01/Alice/A_PXL_1.jpg` et que l'index a été amorcé
- **THEN** l'import d'une source contenant `PXL_1.jpg` au contenu identique ne copie rien et compte un doublon

#### Scenario: Même contenu, autre nom et autre dossier
- **WHEN** une photo source a le même contenu qu'un fichier rangé sous un autre nom dans un autre dossier
- **THEN** le système la détecte comme doublon par son empreinte et ne la copie pas

#### Scenario: Destination non vide sans index
- **WHEN** l'utilisateur lance un import vers une destination qui contient des photos mais pas d'index
- **THEN** le système refuse et indique la commande d'amorçage à lancer

#### Scenario: Reprise d'un amorçage interrompu
- **WHEN** l'amorçage est interrompu puis relancé
- **THEN** les fichiers déjà indexés et inchangés (taille et date de modification) ne sont pas relus
