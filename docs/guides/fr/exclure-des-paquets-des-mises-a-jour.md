---
title: "Exclure des paquets des mises à jour"
description: "Laissez un noyau, une base de données ou une application à sa version quand MonitorFlow met à jour vos serveurs Linux et Windows : des exclusions par site, par serveur et par campagne, sans rien écrire sur les serveurs."
slug: exclure-des-paquets-des-mises-a-jour
lang: fr
translation: exclude-packages-from-updates
---

# Exclure des paquets des mises à jour

Certains paquets ne doivent pas suivre les autres : un noyau sur lequel vous ne redémarrez qu’une fois par trimestre, la version de PostgreSQL avec laquelle une application a été testée, une application Flatpak que vos utilisateurs vérifient d’abord. MonitorFlow les laisse de côté dans ses mises à jour, ponctuelles ou en campagne, sans rien écrire sur les serveurs pour cela.

## Ce qu’une règle désigne

- **Système d’exploitation** : un nom ou un motif de paquet Linux, comme `postgresql-16`, `linux-image-*` ou `kernel*`, ou sous Windows un numéro KB, comme `KB5034441`.
- **winget** : un identifiant de paquet winget, comme `Mozilla.Firefox`.
- **Flatpak** : un identifiant d’application ou une ref, comme `org.mozilla.firefox`.
- **Snap** : un nom de snap, comme `lxd` ou `core*`.

Dans les règles Linux, Flatpak et Snap, `*` remplace n’importe quelle suite de caractères. Les numéros KB et les identifiants winget se nomment exactement, majuscules ou non. Une règle faite seulement de `*` est refusée : pour ne rien mettre à jour, ne lancez pas de mise à jour.

## Exclure sur un site ou un serveur

- **Pour tous les serveurs d’un site** : ouvrez la page du site, section **Exclusions**.
- **Pour un serveur** : ouvrez le serveur, onglet **Mises à jour**, section **Exclusions**. Les règles du site sont listées sous celles du serveur, marquées « Du site ».

Choisissez le type, tapez le nom ou le motif et cliquez sur **Ajouter** ; **Retirer** enlève une règle. Les administrateurs du client peuvent les modifier, et chaque ajout et chaque retrait va au journal d’audit.

Dans l’onglet **Mises à jour** du serveur, un paquet en attente qu’une règle désigne est marqué **Exclu** et ne compte plus parmi les mises à jour restant à installer.

## Exclure dans une campagne

Dans le formulaire de campagne, sous **Quoi installer** :

- **Réglages Linux** : **Paquets exclus**, et **Applications Flatpak exclues** et **Snaps exclus** quand la campagne met à jour ces applications. Séparez les noms par des espaces ou des virgules.
- **Réglages Windows** : **Mises à jour retenues** pour les numéros KB et **Applications retenues** pour les identifiants winget, comme avant.

Les règles d’une campagne s’ajoutent à celles de chaque serveur et de son site. Un paquet ne peut pas être à la fois demandé et exclu par la campagne : le formulaire le signale avant l’enregistrement. La page de la campagne liste ses exclusions.

## Ce qui se passe sur le serveur

MonitorFlow met les règles du site, du serveur et de la campagne dans la commande signée, au moment de l’envoyer : une règle ajoutée après la planification d’une campagne s’applique à ses lots suivants.

- **Debian et Ubuntu** : apt met à niveau tous les paquets en attente sauf les paquets exclus, qui restent à leur version installée. Une mise à niveau qui demande une version plus récente d’un paquet exclu est laissée de côté elle aussi, et la sortie de la commande dit laquelle et pourquoi, comme `libncurses6 not upgraded: needs libtinfo6 (= 6.3-2ubuntu0.4)`.
- **RHEL, Rocky et Alma** : dnf est lancé avec un `--exclude` par règle.
- **Flatpak et Snap** : seules les applications qu’aucune règle ne désigne sont mises à jour.
- **Windows** : les règles KB rejoignent les mises à jour retenues, et les règles winget les applications retenues.

Rien ne reste sur le serveur : ni `apt-mark hold`, ni `dnf versionlock`. Une mise à jour lancée à la main sur le serveur installe tout.

## Paquets bloqués sur le serveur

Les blocages posés par l’administrateur du serveur lui-même (`apt-mark hold`, `dnf versionlock`) restent les siens. apt et dnf continuent de les respecter, et l’onglet **Mises à jour** affiche ces paquets comme **Bloqué sur le serveur**. MonitorFlow ne les pose ni ne les lève jamais : modifiez-les sur le serveur.

## Agents et relais plus anciens

Un agent Linux doit connaître les exclusions pour les appliquer. Tant qu’une règle concerne un serveur dont l’agent ou le relais est plus ancien, ce serveur ne reçoit aucune mise à jour, et la campagne ou l’API en donne la raison : « agent does not know package exclusions yet; update the agent first ». Mettez d’abord à jour l’agent et le relais, dans **Mises à jour › Mises à jour des agents**. Un serveur qu’aucune règle ne concerne est mis à jour comme avant.

## Par l’API

Tout ce qui précède passe par l’API publique (`/api/v1`), décrite dans son document OpenAPI :

- `GET` et `PUT /api/v1/sites/{id}/update-exclusions` et `/api/v1/servers/{id}/update-exclusions` lisent et remplacent les règles d’un site ou d’un serveur ; la réponse d’un serveur liste aussi celles de son site.
- Une campagne prend ses propres règles dans `exclude`, sous la forme `{"manager": "os", "pattern": "linux-image-*"}` ; `manager` vaut `os`, `winget`, `flatpak` ou `snap`.
- Une mise à jour ponctuelle, `POST /api/v1/servers/{id}/commands` avec `apply_updates`, applique les règles du serveur et de son site, et les paramètres de la commande les listent dans `exclude`.
