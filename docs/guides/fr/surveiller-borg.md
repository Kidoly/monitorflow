---
title: "Comment surveiller les sauvegardes Borg"
description: "Sachez si la dernière sauvegarde Borg s’est terminée, quand date son dernier succès, combien de temps elle a pris et ce qu’elle a ajouté, et soyez alerté quand une sauvegarde s’arrête en route ou est trop ancienne, avec le contrôle borg prêt à l’emploi de MonitorFlow."
slug: surveiller-borg
lang: fr
translation: monitor-borg
---

# Comment surveiller les sauvegardes Borg

Une sauvegarde que personne ne surveille échoue en silence. La phrase secrète a changé, la storage box est pleine, la clé SSH a été renouvelée, le minuteur a été coupé après une migration : Borg n’écrit plus d’archive, et vous l’apprenez le jour où il faut restaurer. MonitorFlow lit le dépôt lui-même toutes les 10 minutes, et vous prévient quand la dernière sauvegarde s’est arrêtée en route ou est trop ancienne.

## Pourquoi c’est important

Borg n’écrit une archive que si la sauvegarde va jusqu’au bout. Une exécution qui s’arrête après un moment laisse une archive de point de reprise (`web-1-2026-12-22.checkpoint`), et une qui échoue tout de suite ne laisse rien. Vérifier que `borg create` ou borgmatic se termine par 0 ne suffit pas non plus : le minuteur peut ne pas tourner du tout. Ce qui compte est dans le dépôt : l’heure de la dernière archive complète, et si un point de reprise est venu après.

## Ce que MonitorFlow vérifie

### Le contrôle borg

L’entrée « Sauvegardes Borg » du catalogue (un « Contrôle d’application », sous « Sauvegardes ») fonctionne avec BorgBackup 1.2 à 1.4 sur un serveur Linux, et avec les dépôts qu’écrivent borgmatic ou Vorta. Un contrôle surveille un **travail de sauvegarde** : un dépôt entier, ou la série d’archives dont le nom correspond à « Archives », comme `web-1-*` dans un dépôt que plusieurs serveurs partagent. Toutes les 10 minutes, l’agent lance le programme `borg` installé sur le serveur :

```
borg list --json --bypass-lock --consider-checkpoints --last 50
borg info --json --bypass-lock ::<la dernière archive complète>
```

Il n’analyse jamais de journal. De la dernière archive complète, il lit quand elle s’est terminée, combien de temps elle a pris, et sa taille dédupliquée : ce qu’elle a ajouté au dépôt. Un point de reprise plus récent que cette archive veut dire que la dernière exécution s’est arrêtée avant la fin, dès que ce point de reprise a plus d’une heure : une exécution encore en cours en écrit un toutes les 30 minutes et remplace le précédent.

Les métriques portent le nom du contrôle. Le formulaire le nomme d’après sa série, ou sinon le dernier dossier de son dépôt : `web-1-*` donne `borg_web_1`, et ces métriques, avec le travail comme instance :

| Métrique | Ce que c’est |
| --- | --- |
| `monitorflow_borg_web_1_up` | 1 quand borg a ouvert le dépôt ; 0 avec les étiquettes `reason` et `error` |
| `monitorflow_borg_web_1_jobs` | 1 : le contrôle surveille un travail |
| `monitorflow_borg_web_1_job_status` | 0 : la dernière exécution s’est terminée ; 2 : elle s’est arrêtée avant la fin, l’étiquette `error` nommant son point de reprise |
| `monitorflow_borg_web_1_job_success_age_seconds` | Les secondes écoulées depuis la fin de la dernière archive complète |
| `monitorflow_borg_web_1_job_duration_seconds` | La durée de cette sauvegarde |
| `monitorflow_borg_web_1_job_written_bytes` | Ce que cette sauvegarde a ajouté au dépôt, après déduplication et compression |

Avec « Ajouter les alertes recommandées » coché, ces alertes viennent avec lui :

| Métrique | Avertissement | Critique | Pendant |
| --- | --- | --- | --- |
| `monitorflow_borg_web_1_up` (borg ouvre le dépôt) | Aucun | Sous 1 | 30 minutes |
| `monitorflow_borg_web_1_job_success_age_seconds` | Au-delà de 93 600 (26 heures) | Au-delà de 180 000 (50 heures) | Tout de suite |
| `monitorflow_borg_web_1_job_status` | 1 ou plus | 2 | Tout de suite |
| `monitorflow_borg_web_1_job_status`, absence de données | Après 1 jour | Aucun | |

L’alerte d’âge convient à une sauvegarde quotidienne : une nuit manquée donne un avertissement, deux une alerte critique. L’alerte d’état est critique dès qu’une exécution s’est arrêtée en route. L’alerte d’absence de données se déclenche quand le travail ne remonte plus rien pendant un jour : toutes les archives de la série ont été supprimées par `borg prune`, ou la série a changé de nom.

### Une exécution qui échoue tout de suite

Une exécution qui échoue avant son premier point de reprise, comme une mauvaise phrase secrète ou un disque plein dès le début, ne laisse rien dans le dépôt : c’est l’alerte d’âge qui se déclenche, le lendemain. Pour le savoir tout de suite, surveillez l’unité qui lance la sauvegarde, comme `borgmatic.service` ou `borg-backup.service`, comme l’explique la partie « L’échec lui-même » de [Comment surveiller les sauvegardes restic](surveiller-restic.md) : le contrôle « Un service tourne » sans son alerte habituelle, et une alerte sur sa métrique `failed`.

## Lui donner accès au dépôt

L’agent lance borg sous son propre utilisateur, `monitorflow`, dont le dossier personnel est `/var/lib/monitorflow/agent`, avec un environnement vide hormis `PATH`, `LC_ALL=C` et les variables de borg. Il lit sans prendre le verrou du dépôt, donc il n’écrit jamais dans le dépôt et lit pendant qu’une sauvegarde tourne.

1. **Installez borg** dans `/usr/bin` (depuis les paquets de votre distribution) ou `/usr/local/bin`. L’agent ne lance qu’un `borg` qui appartient à root et que les autres ne peuvent pas modifier, comme un script.
2. **L’accès au dépôt :**
   - **Un dossier local :** l’utilisateur `monitorflow` doit pouvoir le lire, par exemple avec `setfacl -R -m u:monitorflow:rX /srv/borg` et `setfacl -R -d -m u:monitorflow:rX /srv/borg` pour les fichiers que borg écrira ensuite.
   - **Par SSH :** une clé SSH de l’utilisateur `monitorflow`, avec la clé d’hôte du serveur du dépôt dans son `known_hosts` : sans clé d’hôte connue, ssh refuse de se connecter, car personne ne peut répondre à sa question. Sur le serveur du dépôt, restreignez cette clé dans `authorized_keys` : `command="borg serve --append-only --restrict-to-repository /srv/borg/web-1",restrict ssh-ed25519 AAAA...`. Borg 1.x n’a pas de mode lecture seule : `--append-only` empêche cette clé de supprimer ou de modifier des archives. BorgBase permet de marquer une clé en ajout seul dans ses réglages.
3. **La phrase secrète.** Un dépôt Borg a une seule phrase secrète, qui ouvre chaque fichier de chaque sauvegarde qu’il contient : le contrôle la garde scellée, et rien d’autre sur le serveur n’en a besoin. Un dépôt non chiffré n’en a pas : laissez « Phrase secrète » vide.
4. **La clé, avec le chiffrement `keyfile` seulement.** La clé est alors sur le serveur qui sauvegarde, pas dans le dépôt : donnez-en une copie à l’utilisateur de l’agent avec `borg key export /srv/borg | sudo -u monitorflow borg key import /srv/borg -`. Avec `repokey` (le chiffrement par défaut), il n’y a rien à faire.

Si l’agent du serveur a des cibles de ports (`sensors.port_targets` dans `agent.toml`), l’hôte et le port d’un dépôt SSH doivent en faire partie.

**Le cache de borg.** `borg info` a besoin du cache de borg, que borg garde dans le dossier personnel de l’agent (`.cache/borg`) et construit à la première lecture. Pour un grand dépôt distant, cela peut dépasser les 2 minutes du contrôle : construisez-le une fois à la main, et le contrôle ne fera ensuite que le mettre à jour :

```sh
sudo -u monitorflow env BORG_PASSPHRASE='…' borg info --bypass-lock ssh://backup@nas.example.com/./borg
```

## Mise en place

1. Ouvrez « Parc », cliquez sur le serveur qui sauvegarde, et restez sur l’onglet « Capteurs ».
2. Cliquez sur « Ajouter un contrôle » et tapez `borg` dans « Trouver un contrôle ».
3. Choisissez « Sauvegardes Borg », le « Contrôle d’application ».
4. Dans « Dépôt », écrivez le dépôt comme borg le prend : `/srv/borg`, `ssh://backup@nas.example.com/./web-1`, `backup@nas.example.com:web-1`, ou `ssh://u123456@u123456.your-storagebox.de:23/./backups/web-1`. Saisissez sa phrase secrète dans « Phrase secrète ».
5. Quand plusieurs serveurs ou travaux partagent le dépôt, écrivez le nom des archives de ce travail sous « Plus d’options », dans « Archives » : `web-1-*` pour les noms `{hostname}-{now}` de borgmatic. Ajoutez un contrôle par série.
6. Laissez « Ajouter les alertes recommandées » coché, puis cliquez sur « Ajouter le contrôle ».

La phrase secrète est gardée scellée sur le serveur central, chiffrée comme ses autres secrets. Elle n’est plus jamais affichée, jamais écrite dans un journal, et l’API dit seulement si elle est définie. Par l’API, une modification qui change `repository` doit redonner la phrase secrète, pour qu’une phrase secrète gardée n’aille jamais vers un autre dépôt.

Le contrôle tourne toutes les 10 minutes, avec 2 minutes pour répondre.

### Par l’API

```json
POST /api/v1/servers/{id}/sensor_configs
{
  "kind": "borg",
  "name": "borg_web_1",
  "interval_ms": 600000,
  "timeout_ms": 120000,
  "params": {
    "repository": "ssh://backup@nas.example.com/./borg",
    "password": "la-phrase-secrete-du-depot",
    "glob": "web-1-*"
  },
  "default_alerts": true
}
```

Chaque contrôle d’un serveur a besoin d’un nom à lui. `GET /api/v1/check-templates` liste chaque métrique et alerte de chaque type.

## Modifier l’alerte

Les alertes recommandées sont des alertes ordinaires, une par métrique. Pour donner un délai plus long à une sauvegarde hebdomadaire, modifiez l’alerte d’âge de son contrôle : ouvrez-la depuis son incident, cliquez sur « Modifier », et réglez « Avertissement à » et « Critique à » en secondes, comme 691 200 et 1 296 000 (8 jours et 15 jours). Par l’API, ajoutez une alerte avec le nom du travail en instance, tel que l’alerte l’affiche :

```json
POST /api/v1/servers/{id}/thresholds
{
  "metric": "monitorflow_borg_web_1_job_success_age_seconds",
  "instance": "web-1-*",
  "comparison": ">",
  "warning": 691200,
  "critical": 1296000
}
```

## Où part l’alerte

Les alertes s’affichent aussitôt dans « Supervision › Incidents ». Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site. Une alerte critique que personne n’acquitte en 15 minutes part aussi aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l’alerte se déclenche

Le message indique le contrôle, le travail, sa valeur, et le serveur avec son site :

```
Critical: borg_web_1_job_status web-1-* is 2 on backup-1 (paris)
Warning: borg_web_1_job_success_age_seconds web-1-* is 100800 on backup-1 (paris)
Critical: borg_web_1_up is 0 on backup-1 (paris)
```

Quand `borg_web_1_up` vaut 0, son étiquette `reason` dit pourquoi, et son étiquette `error` donne les mots de borg, sans jamais la phrase secrète :

| `reason` | Que vérifier |
| --- | --- |
| `not_installed` | Pas de `borg` dans `/usr/bin` ni `/usr/local/bin` |
| `permission` | Le programme `borg` appartient à un autre utilisateur ou d’autres peuvent le modifier, ou l’utilisateur `monitorflow` ne peut pas lire le dépôt ou écrire son propre cache (`Permission denied`) |
| `login` | Mauvaise phrase secrète (`passphrase supplied in BORG_PASSPHRASE ... is incorrect`), ou pas de clé pour un dépôt `keyfile` (`No key file for repository`) |
| `connect` | borg n’a pas pu ouvrir le dépôt : mauvais chemin, `Repository ... does not exist`, serveur injoignable, clé SSH refusée ou clé d’hôte inconnue |
| `timeout` | Pas de réponse en 2 minutes : un lien lent, ou borg qui construit son cache pour la première fois |

Cliquez sur « Prendre en charge » sur la page de l’alerte, puis vérifiez :

1. **Les dernières exécutions :** `systemctl list-timers` montre quand le minuteur de sauvegarde a tourné et tournera, `journalctl -u borgmatic -n 50` ce qu’il a dit.
2. **Le dépôt tel que l’agent le voit :** `sudo -u monitorflow env BORG_PASSPHRASE='…' borg list --bypass-lock --consider-checkpoints --last 3 ssh://backup@nas.example.com/./borg`.
3. **L’espace :** `df -h` sur le disque du dépôt, ou le quota de la storage box.
4. **Un verrou laissé par une exécution plantée** bloque les sauvegardes suivantes, pas le contrôle : `borg break-lock` le retire, quand aucune sauvegarde ne tourne. `borg prune` supprime les anciens points de reprise.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web et collez la commande affichée sur chaque serveur. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
