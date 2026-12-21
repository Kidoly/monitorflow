---
title: "Comment surveiller les sauvegardes restic"
description: "Sachez pour chaque travail de sauvegarde restic quand date son dernier succès, combien de temps il a pris et ce qu’il a ajouté, et soyez alerté quand une sauvegarde est trop ancienne ou s’arrête, avec le contrôle restic prêt à l’emploi de MonitorFlow."
slug: surveiller-restic
lang: fr
translation: monitor-restic
---

# Comment surveiller les sauvegardes restic

Une sauvegarde que personne ne surveille échoue en silence. Le mot de passe a changé, le disque est plein, la clé du bucket a expiré, le minuteur a été coupé après une migration : restic n’écrit plus d’instantané, et vous l’apprenez le jour où il faut restaurer. MonitorFlow lit le dépôt lui-même toutes les 10 minutes, et vous prévient quand la dernière sauvegarde d’un travail est trop ancienne.

## Pourquoi c’est important

restic n’écrit un instantané que si la sauvegarde réussit. Une exécution qui échoue ne laisse rien, donc le dépôt ne montre aucune erreur, seulement un dernier instantané qui vieillit. Vérifier que le programme de sauvegarde se termine par 0 ne suffit pas non plus : le minuteur peut ne pas tourner du tout, ou sauvegarder le mauvais dossier. Ce qui compte est dans le dépôt : pour chaque travail, l’heure de son dernier instantané.

## Ce que MonitorFlow vérifie

### Le contrôle restic

L’entrée « Sauvegardes restic » du catalogue (un « Contrôle d’application », sous « Sauvegardes ») fonctionne avec restic 0.14 ou plus récent sur un serveur Linux. Toutes les 10 minutes, l’agent lance le programme `restic` installé sur le serveur :

```
restic snapshots --json --no-lock --no-cache --latest 1 --group-by host,paths
```

Il n’analyse jamais de journal. Chaque groupe d’instantanés est un **travail de sauvegarde** : les instantanés d’un serveur et des mêmes dossiers, comme `web-1:/etc,/home`. Les étiquettes s’ajoutent quand un groupe en a. Pour le dernier instantané de chaque travail, il lit :

- quand il s’est terminé, donc l’âge du dernier succès ;
- combien de temps il a pris, et ce qu’il a ajouté au dépôt, à partir de restic 0.17 (les versions plus anciennes ne les enregistrent pas).

Les métriques portent le nom du contrôle, une par travail avec le travail comme instance :

| Métrique | Ce que c’est |
| --- | --- |
| `monitorflow_restic_up` | 1 quand restic a ouvert le dépôt ; 0 avec les étiquettes `reason` et `error` |
| `monitorflow_restic_jobs` | Le nombre de travaux du dépôt |
| `monitorflow_restic_job_status` | 0 : le dernier instantané est là (restic n’enregistre que les succès) |
| `monitorflow_restic_job_success_age_seconds` | Les secondes écoulées depuis la fin du dernier instantané du travail |
| `monitorflow_restic_job_duration_seconds` | La durée de la dernière sauvegarde du travail |
| `monitorflow_restic_job_written_bytes` | Ce que la dernière sauvegarde du travail a ajouté au dépôt, compressé |

Avec « Ajouter les alertes recommandées » coché, ces alertes viennent avec lui :

| Métrique | Avertissement | Critique | Pendant |
| --- | --- | --- | --- |
| `monitorflow_restic_up` (restic ouvre le dépôt) | Aucun | Sous 1 | 30 minutes |
| `monitorflow_restic_job_success_age_seconds` | Au-delà de 93 600 (26 heures) | Au-delà de 180 000 (50 heures) | Tout de suite |
| `monitorflow_restic_job_status` | 1 ou plus | 2 | Tout de suite |
| `monitorflow_restic_job_status`, absence de données | Après 1 jour | Aucun | |

L’alerte d’âge convient à une sauvegarde quotidienne : une nuit manquée donne un avertissement, deux une alerte critique. L’alerte sur `job_status` est commune aux autres outils de sauvegarde, qui enregistrent les échecs ; avec restic elle reste muette. L’alerte d’absence de données se déclenche quand un travail déjà vu ne remonte plus rien pendant un jour : tous ses instantanés ont été oubliés, ou le groupe a changé de nom. Quand vous supprimez un travail exprès, désactivez son alerte d’absence de données pour ce travail (voir plus bas).

### L’échec lui-même

Comme un échec ne laisse pas d’instantané, c’est l’alerte d’âge qui se déclenche, le lendemain. Pour le savoir tout de suite, surveillez l’unité qui lance la sauvegarde. Avec un minuteur systemd, l’unité est un service comme `restic-backup.service`, inactif entre deux exécutions, donc son alerte habituelle « tourne » ne convient pas :

1. Ajoutez le contrôle « Un service tourne » avec le nom de l’unité dans « Service », et décochez « Lever une alerte critique en cas d’échec ».
2. Ajoutez une alerte sur sa métrique `failed` par l’API, critique dès que la dernière exécution a échoué :

```json
POST /api/v1/servers/{id}/thresholds
{ "metric": "monitorflow_service_restic_backup_failed", "comparison": ">=", "critical": 1 }
```

Avec cron plutôt que systemd, voir [Comment surveiller cron et les tâches planifiées sous Linux](surveiller-cron.md).

## Lui donner une clé et un accès en lecture seule

L’agent lance restic sous son propre utilisateur, `monitorflow`, avec un environnement vide à part `PATH`, `LC_ALL=C` et les variables de restic. Il lit seulement les instantanés et n’écrit jamais dans le dépôt.

1. **Installez restic** dans `/usr/bin` (paquets de votre distribution) ou `/usr/local/bin`. L’agent ne lance qu’un `restic` qui appartient à root et que les autres ne peuvent pas modifier, comme un script.
2. **Donnez à MonitorFlow sa propre clé**, pour pouvoir la retirer seule plus tard, sans changer le mot de passe de vos sauvegardes :

   ```sh
   restic -r /srv/restic key add
   ```

   restic demande un mot de passe existant, puis le nouveau : saisissez le nouveau dans le contrôle.
3. **Donnez-lui accès au stockage :**
   - **Un dossier local :** l’utilisateur `monitorflow` doit pouvoir le lire, par exemple `setfacl -R -m u:monitorflow:rX /srv/restic` et `setfacl -R -d -m u:monitorflow:rX /srv/restic` pour les fichiers que restic écrira ensuite.
   - **`sftp:`** : une clé SSH de l’utilisateur `monitorflow` (son dossier personnel est `/var/lib/monitorflow/agent`), avec la clé d’hôte du serveur dans son `known_hosts`. Sans clé d’hôte connue, ssh refuse de se connecter.
   - **`s3:`** : une clé d’accès avec `s3:GetObject` et `s3:ListBucket` sur le bucket, et rien d’autre.
   - **`b2:`** : une clé d’application avec des droits de lecture sur le bucket.
   - **`azure:`** : le nom du compte de stockage et une clé. Une clé de compte peut écrire : préférez un compte de stockage qui ne contient que les sauvegardes.
   - **`rest:`** : un utilisateur de rest-server. Le mode `--append-only` de rest-server n’empêche pas la lecture ; avec `--private-repos`, l’utilisateur doit être celui du dépôt.

   Le compte du stockage va dans « Compte du stockage », son secret dans « Clé du stockage », tous deux sous « Plus d’options ». L’agent les donne à restic sous `AWS_ACCESS_KEY_ID` et `AWS_SECRET_ACCESS_KEY`, `B2_ACCOUNT_ID` et `B2_ACCOUNT_KEY`, `AZURE_ACCOUNT_NAME` et `AZURE_ACCOUNT_KEY`, ou `RESTIC_REST_USERNAME` et `RESTIC_REST_PASSWORD`.

Les dépôts `rclone:`, `gs:` et `swift:` sont refusés : les réglages de rclone peuvent nommer un programme à lancer, et les autres prennent leurs identifiants dans un fichier ou dans plusieurs variables.

Si l’agent du serveur a des cibles de port (`sensors.port_targets` dans `agent.toml`), l’hôte d’un dépôt `sftp:`, `rest:` ou `s3:` doit en faire partie. `b2:` et `azure:` y sont refusés, car leurs adresses sont celles de leur fournisseur.

## Mise en place

1. Ouvrez « Parc », cliquez sur le serveur qui porte le dépôt ou ses identifiants, et restez sur l’onglet « Capteurs ».
2. Cliquez sur « Ajouter un contrôle » et tapez `restic` dans « Trouver un contrôle ».
3. Choisissez « Sauvegardes restic », le « Contrôle d’application ».
4. Dans « Dépôt », écrivez le dépôt comme restic l’écrit : `/srv/restic`, `sftp:backup@nas:/srv/restic`, `s3:s3.amazonaws.com/mes-sauvegardes`, `b2:mes-sauvegardes:serveurs`. Saisissez la clé de MonitorFlow dans « Mot de passe », et les identifiants du stockage sous « Plus d’options » s’il en demande.
5. Laissez « Ajouter les alertes recommandées » coché, puis cliquez sur « Ajouter le contrôle ».

Le mot de passe et la clé du stockage sont gardés scellés sur le serveur central, chiffrés comme ses autres secrets. Ils ne sont plus jamais affichés, jamais écrits dans un journal, et l’API dit seulement s’ils sont définis. Par l’API, une modification qui change `repository` doit redonner le mot de passe, pour qu’un mot de passe gardé n’aille jamais vers un autre dépôt.

Le contrôle tourne toutes les 10 minutes, avec 2 minutes pour répondre : un dépôt derrière un lien lent peut mettre quelques secondes à se lister.

« Un travail par », sous « Plus d’options », dit quels instantanés forment un travail : « Serveur et dossiers » par défaut, comme `restic forget` les regroupe. Choisissez « Serveur » quand chaque serveur sauvegarde des dossiers qui changent avec le temps, ou « Serveur, dossiers et étiquettes » quand les étiquettes distinguent les travaux.

### Par l’API

```json
POST /api/v1/servers/{id}/sensor_configs
{
  "kind": "restic",
  "interval_ms": 600000,
  "timeout_ms": 120000,
  "params": {
    "repository": "s3:s3.amazonaws.com/mes-sauvegardes",
    "password": "la-cle-creee-pour-monitorflow",
    "storage_user": "AKIA...",
    "storage_key": "la-cle-d-acces-secrete"
  },
  "default_alerts": true
}
```

`GET /api/v1/check-templates` liste toutes les métriques et alertes de chaque type.

## Modifier l’alerte

Les alertes recommandées sont des alertes ordinaires, une par métrique, pour tous les travaux. Pour donner un délai plus long à un seul travail, comme une sauvegarde hebdomadaire, ajoutez une alerte sur ce travail seul : la même métrique avec le nom du travail en instance, tel que l’alerte l’affiche.

```json
POST /api/v1/servers/{id}/thresholds
{
  "metric": "monitorflow_restic_job_success_age_seconds",
  "instance": "nas:/srv/archive",
  "comparison": ">",
  "warning": 691200,
  "critical": 1296000
}
```

Soit 8 jours et 15 jours. La même chose avec `"kind": "nodata"` et `"enabled": false` sur `monitorflow_restic_job_status` désactive l’alerte d’absence de données d’un travail supprimé exprès. Pour changer le délai de tous les travaux, ouvrez l’alerte depuis son incident, cliquez sur « Modifier », et réglez « Avertissement à » et « Critique à » en secondes ; « Appliquer à » choisit ce serveur ou tous ceux du site.

## Où part l’alerte

Les alertes s’affichent aussitôt dans « Supervision › Incidents ». Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site. Une alerte critique que personne n’acquitte en 15 minutes part aussi aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l’alerte se déclenche

Le message indique le contrôle, le travail, sa valeur, et le serveur avec son site :

```
Warning: restic_job_success_age_seconds web-1:/etc,/home is 100800 on backup-1 (paris)
Critical: restic_up is 0 on backup-1 (paris)
```

Quand `restic_up` vaut 0, son étiquette `reason` dit pourquoi, et son étiquette `error` donne les mots de restic, sans jamais le mot de passe :

| `reason` | Que vérifier |
| --- | --- |
| `not_installed` | Pas de `restic` dans `/usr/bin` ni `/usr/local/bin` |
| `permission` | Le programme `restic` appartient à un autre utilisateur ou d’autres peuvent le modifier, ou l’utilisateur `monitorflow` ne peut pas lire le dépôt (`permission denied`, `access denied`) |
| `login` | Mauvais mot de passe (`wrong password or no key found`) : la clé a été retirée, ou un autre mot de passe a été saisi |
| `connect` | restic n’a pas pu ouvrir le dépôt : mauvais chemin ou adresse, stockage injoignable, bucket absent, identifiants refusés |
| `timeout` | Pas de réponse en 2 minutes : un lien lent, ou un stockage qui ne répond pas |

Cliquez sur « Prendre en charge » sur la page de l’alerte, puis vérifiez :

1. **Les dernières exécutions :** `systemctl list-timers` montre quand le minuteur de sauvegarde a tourné et tournera, `journalctl -u restic-backup -n 50` ce qu’il a dit.
2. **Le dépôt tel que l’agent le voit :** `sudo -u monitorflow env RESTIC_PASSWORD='…' restic -r /srv/restic snapshots --latest 1`.
3. **L’espace :** `df -h` pour un dépôt local ou sftp, le quota du bucket pour un dépôt dans le nuage.
4. **Un verrou laissé par une exécution plantée** bloque les sauvegardes suivantes, pas le contrôle : `restic unlock` retire les verrous périmés.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web et collez la commande affichée sur chaque serveur. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
