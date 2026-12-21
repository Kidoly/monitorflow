---
title: "Comment surveiller Proxmox Backup Server"
description: "Sachez pour chaque VM, conteneur et hôte sauvegardé sur Proxmox Backup Server si sa dernière sauvegarde a réussi, quand date son dernier succès, combien de temps elle a pris et sa taille, et suivez ses travaux de synchronisation et de vérification, avec le contrôle pbs prêt à l’emploi de MonitorFlow."
slug: surveiller-proxmox-backup-server
lang: fr
translation: monitor-proxmox-backup-server
---

# Comment surveiller Proxmox Backup Server

Proxmox Backup Server garde toutes les sauvegardes d’un cluster Proxmox VE, et ses échecs restent silencieux jusqu’à la restauration. La sauvegarde d’une VM échoue chaque nuit parce que son disque est verrouillé, un datastore se remplit, une synchronisation vers le second site s’est arrêtée après un changement de mot de passe, une vérification trouve un bloc abîmé : chacun n’est qu’une ligne rouge dans une liste de tâches que personne ne lit. MonitorFlow lit l’API du serveur toutes les 10 minutes et vous dit quelle sauvegarde a échoué ou est trop ancienne.

## Pourquoi c’est important

Proxmox VE envoie son propre e-mail quand une sauvegarde planifiée échoue, mais seulement si l’envoi de mails fonctionne sur chaque nœud, et rien du tout quand la planification a été supprimée ou qu’une VM en a été oubliée. Ce qui compte est sur Proxmox Backup Server : le dernier snapshot de chaque VM, conteneur ou hôte, si la dernière exécution après lui a échoué, et si sa vérification l’a trouvé abîmé. Les travaux de synchronisation et de vérification comptent autant : une copie vers un autre site arrêtée depuis un mois est une sauvegarde que vous n’avez pas.

## Ce que MonitorFlow vérifie

### Le contrôle pbs

L’entrée « Proxmox Backup Server » du catalogue (un « Contrôle d’application », sous « Sauvegardes ») fonctionne avec Proxmox Backup Server 3 ou plus récent. Le contrôle tourne depuis une sonde : le serveur central ou un relais du site appelle `https://<serveur>:8007` avec un jeton d’API en lecture seule. Rien n’est installé sur le serveur de sauvegarde. Toutes les 10 minutes, il lit :

- chaque datastore et ses namespaces, et les snapshots de chaque **groupe de sauvegarde** (`vm/100`, `ct/105`, `host/web-1`) : un groupe est un **travail de sauvegarde** ;
- les exécutions de sauvegarde de la dernière semaine, dans sa liste de tâches, pour savoir si la dernière exécution d’un groupe a échoué après son dernier snapshot ;
- chaque **travail de synchronisation** et **travail de vérification**, avec sa dernière exécution.

Il n’analyse jamais de journal. Chaque travail est une instance, nommée `store1/vm/100` (`store1/clients/vm/100` dans le namespace `clients`), `sync/<id>` et `verify/<id>`, avec les étiquettes `datastore`, `type` (`backup`, `sync` ou `verify`) et `namespace` quand il y en a un.

Les métriques portent le nom du contrôle, `pbs` par défaut :

| Métrique | Ce que c’est |
| --- | --- |
| `monitorflow_pbs_up` | 1 quand l’API a répondu, étiquette `version` ; 0 avec les étiquettes `reason` et `error` |
| `monitorflow_pbs_jobs` | Le nombre de travaux trouvés par le contrôle |
| `monitorflow_pbs_job_status` | Par travail, sa dernière exécution : 0 réussie, 1 réussie avec des avertissements, 2 échouée (étiquette `error`) |
| `monitorflow_pbs_job_success_age_seconds` | Les secondes écoulées depuis le dernier succès du travail |
| `monitorflow_pbs_job_duration_seconds` | La durée de cette exécution |
| `monitorflow_pbs_job_written_bytes` | La taille du dernier snapshot du groupe |

Une sauvegarde qui échoue ne laisse pas de snapshot, seulement sa tâche : l’état du groupe vaut 2 avec l’erreur de la tâche, comme `backup ended but finished flag is not set.`. Un dernier snapshot dont la vérification a échoué donne aussi 2, avec `its last backup failed its verification` : la sauvegarde existe mais on ne peut pas s’y fier. La taille est celle du snapshot telle que Proxmox Backup Server l’affiche, avant déduplication : ce qu’une restauration rend, pas ce que la sauvegarde a ajouté au datastore.

Avec « Ajouter les alertes recommandées » coché, ces alertes viennent avec lui :

| Métrique | Avertissement | Critique | Pendant |
| --- | --- | --- | --- |
| `monitorflow_pbs_up` (l’API répond) | Aucun | Sous 1 | 30 minutes |
| `monitorflow_pbs_job_success_age_seconds` | Au-delà de 93 600 (26 heures) | Au-delà de 180 000 (50 heures) | Tout de suite |
| `monitorflow_pbs_job_status` | 1 ou plus | 2 | Tout de suite |
| `monitorflow_pbs_job_status`, absence de données | Après 1 jour | Aucun | |

L’alerte d’âge convient aux travaux quotidiens : une nuit manquée donne un avertissement, deux une alerte critique. L’alerte d’absence de données se déclenche quand un travail ne remonte plus rien pendant un jour : son groupe a été entièrement élagué, ou les sauvegardes d’une VM sont passées sur un autre datastore.

**Deux détails.** Sa liste de tâches nomme un groupe sans son namespace : un groupe dont l’ID se trouve dans deux namespaces d’un même datastore est donc lu depuis ses seuls snapshots. Sa dernière exécution échouée n’est pas vue, et l’alerte d’âge se déclenche quand même. Un datastore sur un support amovible non monté est laissé de côté jusqu’à ce qu’il le soit.

## Lui donner un jeton en lecture seule

Sur le serveur de sauvegarde, en root, créez un utilisateur sans mot de passe et un jeton pour lui, puis donnez aux deux le rôle intégré `Audit` sur `/` et `RemoteAudit` sur `/remote`. Un jeton n’obtient que ce que son utilisateur a aussi, d’où chaque droit donné deux fois :

```sh
proxmox-backup-manager user create monitorflow@pbs
proxmox-backup-manager user generate-token monitorflow@pbs monitorflow
proxmox-backup-manager acl update / Audit --auth-id monitorflow@pbs
proxmox-backup-manager acl update / Audit --auth-id 'monitorflow@pbs!monitorflow'
proxmox-backup-manager acl update /remote RemoteAudit --auth-id monitorflow@pbs
proxmox-backup-manager acl update /remote RemoteAudit --auth-id 'monitorflow@pbs!monitorflow'
```

`generate-token` affiche le secret du jeton une seule fois, dans `value` : copiez-le. `Audit` permet au jeton de lire les datastores, les snapshots, sa liste de tâches et les travaux de vérification, jamais le contenu d’une sauvegarde, et de ne rien modifier. Sans `RemoteAudit`, Proxmox Backup Server ne liste aucun travail de synchronisation, sans erreur. Dans l’interface web, la même chose se fait dans « Configuration › Access Control » : « User Management », « API Token », puis « Permissions ».

**Le certificat.** Proxmox Backup Server crée son propre certificat auto-signé à l’installation. Sauf si vous lui en avez donné un que votre sonde reconnaît, copiez son empreinte SHA-256 : `proxmox-backup-manager cert info` l’affiche en `Fingerprint (sha256)`, et le bouton « Show Fingerprint » de son « Dashboard » aussi.

## Mise en place

1. Dans « Parc », cliquez sur « Ajouter », puis sur « Ajouter un équipement ». Donnez-lui un nom comme `pbs-1` et l’adresse du serveur de sauvegarde. Si l’agent tourne sur le serveur de sauvegarde, vous pouvez plutôt ajouter le contrôle à la ligne de ce serveur : ouvrez-le depuis « Parc ».
2. Dans son onglet « Capteurs », choisissez « Ajouter un contrôle », puis « Proxmox Backup Server ». Sur la ligne d’un serveur, tapez d’abord `proxmox backup` dans « Trouver un contrôle ».
3. Sur un équipement, laissez « Adresse à vérifier » vide pour utiliser son adresse. Sur la ligne d’un serveur, écrivez dans « Adresse » le nom ou l’adresse par lequel la sonde le joint. Laissez « Port » à `8007`.
4. Collez le secret du jeton dans « Secret du jeton », et l’empreinte dans « Empreinte du certificat », deux-points permis. Sous « Plus d’options », « ID du jeton » contient `monitorflow@pbs!monitorflow` : changez-le si vous avez nommé le jeton autrement.
5. « Vérifié depuis » choisit le relais du site ou le serveur central : prenez celui qui joint le port 8007.
6. Laissez « Ajouter les alertes recommandées » coché, puis cliquez sur « Ajouter le contrôle ».

Le secret du jeton est gardé scellé sur le serveur central, chiffré comme ses autres secrets. Il n’est plus jamais affiché, jamais écrit dans un journal ni dans le journal d’audit, et n’est donné qu’au serveur central ou au relais qui fait le contrôle, par son lien chiffré. Le certificat est toujours vérifié, par les autorités reconnues de la sonde ou par l’empreinte : il n’y a pas moyen de s’en passer, car le jeton partirait alors chez quiconque répond. Un jeton gardé ne suit jamais le contrôle vers une autre adresse ou un autre port : changez-les et redonnez le secret.

Le contrôle tourne toutes les 10 minutes, avec 2 minutes pour répondre.

### Par l’API

```json
POST /api/v1/servers/{id}/sensor_configs
{
  "kind": "pbs",
  "interval_ms": 600000,
  "timeout_ms": 120000,
  "probe": "central",
  "params": {
    "port": "8007",
    "token_id": "monitorflow@pbs!monitorflow",
    "token": "le-secret-du-jeton",
    "fingerprint": "8a:80:54:e6:..."
  },
  "default_alerts": true
}
```

`probe` vaut `central` ou l’ID du relais. Sur la ligne d’un serveur, ajoutez `host` dans `params`. `GET /api/v1/check-templates` liste chaque métrique et alerte de chaque type.

## Modifier l’alerte

Les alertes recommandées sont des alertes ordinaires, une par métrique. Pour donner un délai plus long à un travail hebdomadaire, ajoutez une alerte pour son instance : ouvrez l’alerte d’âge depuis son incident, ou par l’API, avec le nom du travail en instance :

```json
POST /api/v1/servers/{id}/thresholds
{
  "metric": "monitorflow_pbs_job_success_age_seconds",
  "instance": "store1/vm/200",
  "comparison": ">",
  "warning": 691200,
  "critical": 1296000
}
```

691 200 et 1 296 000 secondes font 8 et 15 jours. Une synchronisation qui tourne toutes les heures peut recevoir un délai plus court de la même façon, comme `sync/offsite` avec 7 200 et 14 400.

## Où part l’alerte

Les alertes s’affichent aussitôt dans « Supervision › Incidents ». Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site. Une alerte critique que personne n’acquitte en 15 minutes part aussi aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l’alerte se déclenche

Le message indique le contrôle, le travail, sa valeur, et l’équipement avec son site :

```
Critical: pbs_job_status store1/vm/100 is 2 on pbs-1 (paris)
Warning: pbs_job_success_age_seconds sync/offsite is 100800 on pbs-1 (paris)
Critical: pbs_up is 0 on pbs-1 (paris)
```

Quand `pbs_up` vaut 0, son étiquette `reason` dit pourquoi, et son étiquette `error` donne les mots du serveur, sans jamais le jeton :

| `reason` | Que vérifier |
| --- | --- |
| `login` | Le jeton a été refusé (401) : mauvais ID ou secret, ou jeton supprimé ou expiré |
| `permission` | Le jeton ne peut pas lire un chemin (403) : donnez-lui, ainsi qu’à son utilisateur, `Audit` sur `/` |
| `tls` | Le certificat n’est pas reconnu, ou a changé depuis que l’empreinte a été donnée : l’erreur affiche son empreinte actuelle. Un certificat renouvelé demande la nouvelle |
| `connect` | Rien ne répond à l’adresse et au port depuis la sonde : un pare-feu, ou une mauvaise adresse |
| `timeout` | Pas de réponse en 2 minutes |
| `protocol` | Une réponse que le contrôle ne comprend pas, comme la page d’un proxy au lieu de l’API |

Cliquez sur « Prendre en charge » sur la page de l’alerte, puis vérifiez :

1. **La tâche :** sur Proxmox Backup Server, « Administration › Tasks », ou le « Content » du datastore, montre l’exécution échouée et son journal. Sur Proxmox VE, le journal de la tâche de sauvegarde en dit souvent plus, comme une VM qui n’a pas pu être figée.
2. **L’espace :** le « Summary » du datastore montre son remplissage ; l’élagage (prune) et le ramasse-miettes (garbage collection) libèrent de la place.
3. **Une vérification échouée :** relancez « Verify » sur le snapshot ; s’il échoue encore, la sauvegarde suivante réécrit les blocs abîmés.
4. **Une synchronisation :** le journal de sa dernière exécution nomme en général la cause, comme le mot de passe ou le certificat d’un remote qui a changé.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web et collez la commande affichée sur chaque serveur. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
