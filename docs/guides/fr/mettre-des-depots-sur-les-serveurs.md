---
title: "Mettre un dépôt de paquets sur vos serveurs"
description: "Ajoutez un dépôt apt ou dnf à côté de ceux de la distribution sur un serveur Linux ou sur tout un site, avec sa propre clé de signature et un identifiant si besoin, voyez où il est en place, et retirez-le."
slug: mettre-des-depots-sur-les-serveurs
lang: fr
translation: put-repositories-on-servers
---

# Mettre un dépôt de paquets sur vos serveurs

Une distribution ne contient pas tout : Docker, GitLab, PostgreSQL, Grafana et bien d’autres publient leurs paquets dans leurs propres dépôts, et vous avez peut-être le vôtre. MonitorFlow ajoute un tel dépôt à vos serveurs Linux, à côté de ceux de leur distribution, et ses paquets apparaissent alors parmi les mises à jour de chaque serveur.

## Avant de commencer

Le dépôt doit exister dans MonitorFlow, avec son adresse, sa clé de signature et un identifiant s’il en demande un. Il s’ajoute dans **Mises à jour › Dépôts de paquets** (voir [Ajouter un dépôt de paquets](ajouter-un-depot-de-paquets.md)), ou par l’API. De là, **Installer sur…** le met aussi sur un site ou un serveur. Un dépôt que les serveurs téléchargent directement appartient à un client ; un dépôt copié par le miroir est partagé par tous.

## L’ajouter à un serveur ou à un site

- **Pour un serveur** : ouvrez le serveur, onglet **Mises à jour**, section **Dépôts supplémentaires**. Les dépôts de son site y sont aussi, marqués « Du site ».
- **Pour tous les serveurs d’un site** : ouvrez la page du site, section **Dépôts supplémentaires**. Les serveurs ajoutés plus tard au site les reçoivent aussi.

Choisissez le dépôt et cliquez sur **Ajouter**. Les administrateurs du client peuvent le faire, et chaque ajout et chaque retrait va au journal d’audit. Un site et un serveur en prennent 16 au plus chacun.

La liste d’un serveur ne propose que les dépôts de son format de paquets, apt ou dnf. Un dépôt reste fait pour une distribution, et souvent une seule version : celui de Docker pour Debian 13 n’est pas celui pour Ubuntu 24.04.

## Où il en est

| État | Ce que cela veut dire |
|---|---|
| En place | Le serveur a lu le dépôt et installe depuis lui |
| En route | Le serveur le reçoit à son prochain contact |
| En attente | Autre chose passe avant : une campagne qui utilise les sources de paquets, un serveur hors ligne, un miroir en cours de copie |
| Échec | Le serveur n’a pas pu l’utiliser. Son propre message est affiché, et ses sources ont été remises comme elles étaient |
| Impossible | La raison est donnée : un autre format de paquets, Windows, ou un agent ou un relais trop ancien |

Un échec n’est pas renvoyé tout seul. Corrigez la cause, puis cliquez sur **Réessayer**. Sur un site, **Serveurs qui ne l’ont pas encore** liste les serveurs qui restent, et pourquoi.

## Le retirer

Cliquez sur **Retirer** sur sa ligne. Le serveur supprime le fichier du dépôt, sa clé et son identifiant, et ce que MonitorFlow n’a jamais touché reste en place. Les paquets déjà installés depuis ce dépôt restent installés, sans mises à jour. Un dépôt ne se supprime de MonitorFlow qu’une fois retiré de tous les sites et de tous les serveurs.

## Ce qui est écrit sur le serveur

- **Debian et Ubuntu** : un fichier dans `/etc/apt/sources.list.d`, sa clé dans `/etc/apt/keyrings`, et l’identifiant, s’il y en a un, dans `/etc/apt/auth.conf.d`.
- **RHEL, Rocky et Alma** : un fichier dans `/etc/yum.repos.d`, sa clé dans `/etc/pki/rpm-gpg`, et l’identifiant, s’il y en a un, dans `/etc/dnf/vars`.

Tous leurs noms commencent par `monitorflow`. Les fichiers qui contiennent un identifiant ne sont lisibles que par root, et l’identifiant n’apparaît jamais dans les commandes, le journal d’audit ni les journaux. Sur Debian et Ubuntu, chaque dépôt n’est accepté qu’avec sa propre clé : celle de Docker ne vaut pas pour les paquets de GitLab. Sur RHEL, Rocky et Alma, dnf ajoute la clé d’un dépôt à celles de rpm au premier paquet installé depuis lui, et rpm accepte ensuite cette clé pour tous les paquets. Elle y reste après le retrait du dépôt, comme les paquets : `rpm -qa 'gpg-pubkey*'` liste les clés, `rpm -e` en retire une.

Si le même dépôt est déjà sur le serveur, installé à la main avec une autre clé, apt refuse de lire les deux : retirez d’abord celui posé à la main.

## Pendant les campagnes et les montées de version

Une campagne fixée sur un instantané du miroir met ces dépôts de côté le temps de son passage, puis les remet : leurs paquets attendent la fin de la campagne. Une montée de version majeure désactive tous les dépôts tiers, et MonitorFlow renvoie ensuite ceux qui sont encore attribués. Retirez le dépôt de l’ancienne version et ajoutez celui de la nouvelle.

## Par l’API

Tout ce qui précède passe par l’API publique (`/api/v1`), décrite dans son document OpenAPI :

- `GET` et `POST /api/v1/servers/{id}/repositories` listent et ajoutent les dépôts d’un serveur ; `DELETE /api/v1/servers/{id}/repositories/{repository_id}` en retire un.
- `POST /api/v1/servers/{id}/repositories/apply` réessaie.
- Les mêmes routes existent sous `/api/v1/sites/{id}/repositories`.
