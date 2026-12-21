---
title: "Comment surveiller Windows Server Backup"
description: "Sachez si la dernière sauvegarde Windows Server Backup a réussi, quand le serveur a été sauvegardé pour la dernière fois et combien de temps cela a pris, et soyez alerté quand une sauvegarde échoue ou est trop ancienne, avec le contrôle windows_backup prêt à l’emploi de MonitorFlow."
slug: surveiller-windows-server-backup
lang: fr
translation: monitor-windows-server-backup
---

# Comment surveiller Windows Server Backup

Windows Server Backup échoue en silence. Le disque de sauvegarde a été remplacé par un disque qui n’est pas préparé pour lui, le mot de passe du partage réseau a changé, la cible est pleine, la planification a disparu avec une réinstallation : la seule trace est une ligne dans la console de sauvegarde ou le journal d’événements, que personne n’ouvre avant une restauration. MonitorFlow interroge Windows Server Backup lui-même toutes les 10 minutes, et vous prévient quand la dernière sauvegarde a échoué ou est trop ancienne.

## Pourquoi c’est important

Windows Server Backup n’envoie aucun e-mail et ne lève aucune alerte. Une sauvegarde échouée se voit dans sa console, dans l’« Observateur d’événements », et nulle part ailleurs. Une sauvegarde absente ne se voit nulle part : quand la planification a disparu ou que la tâche qui lance `wbadmin` s’est arrêtée, rien n’échoue. Ce qui compte est ce que Windows garde dans son résumé de sauvegarde : l’heure de la dernière sauvegarde, son résultat, et l’heure de la dernière qui a réussi.

## Ce que MonitorFlow vérifie

### Le contrôle windows_backup

L’entrée « Windows Server Backup » du catalogue (un « Contrôle d’application », sous « Sauvegardes ») fonctionne sur Windows Server 2012 et plus récent avec la fonctionnalité Windows Server Backup installée. Toutes les 10 minutes, l’agent lance un script intégré, le même sur chaque serveur, sans rien à remplir :

```
Get-WBSummary
Get-WBPolicy
Get-WBJob -Previous 1
```

Il n’analyse jamais de journal ni le journal d’événements. La sauvegarde du serveur est un **travail de sauvegarde**, nommé `scheduled` : sa dernière exécution et son dernier succès viennent du résumé, sa durée de la dernière opération de sauvegarde. Les sauvegardes que `wbadmin start backup` lance depuis une tâche planifiée comptent comme le même travail, car Windows les compte dans le même résumé. L’étiquette `repository` indique où est allée la dernière sauvegarde : `E:`, `\\nas\backups`, ou un volume comme `\\?\Volume{...}` pour un disque de sauvegarde dédié.

Les métriques portent le nom du contrôle, `windows_backup` par défaut :

| Métrique | Ce que c’est |
| --- | --- |
| `monitorflow_windows_backup_up` | 1 quand Windows Server Backup a répondu ; 0 avec les étiquettes `reason` et `error` |
| `monitorflow_windows_backup_jobs` | 1, ou 0 sur un serveur sans planification qui n’a jamais fait de sauvegarde |
| `monitorflow_windows_backup_job_status` | 0 : la dernière sauvegarde a réussi ; 2 : elle a échoué, l’étiquette `error` portant le message de Windows |
| `monitorflow_windows_backup_job_success_age_seconds` | Les secondes écoulées depuis la dernière sauvegarde réussie |
| `monitorflow_windows_backup_job_duration_seconds` | La durée de la dernière sauvegarde, quand Windows a encore son opération |

Windows Server Backup ne dit ni combien une sauvegarde a écrit, ni qu’elle s’est terminée avec des avertissements : il n’y a pas de `job_written_bytes`, et l’état vaut 0 ou 2.

Avec « Ajouter les alertes recommandées » coché, ces alertes viennent avec lui :

| Métrique | Avertissement | Critique | Pendant |
| --- | --- | --- | --- |
| `monitorflow_windows_backup_up` (Windows Server Backup répond) | Aucun | Sous 1 | 30 minutes |
| `monitorflow_windows_backup_job_success_age_seconds` | Au-delà de 93 600 (26 heures) | Au-delà de 180 000 (50 heures) | Tout de suite |
| `monitorflow_windows_backup_job_status` | 1 ou plus | 2 | Tout de suite |
| `monitorflow_windows_backup_job_status`, absence de données | Après 1 jour | Aucun | |

L’alerte d’âge convient à une sauvegarde quotidienne : une nuit manquée donne un avertissement, deux une alerte critique. L’alerte d’état est critique dès que la dernière sauvegarde a échoué, et se résout avec la suivante qui réussit.

**Un serveur sans aucune sauvegarde** n’a pas de travail : `jobs` vaut 0 et aucune alerte de sauvegarde ne peut se déclencher. Après avoir ajouté le contrôle, regardez sa ligne dans l’onglet « Capteurs » : elle doit dire quand la dernière sauvegarde a réussi.

## Donner l’accès à l’agent

Windows Server Backup ne répond qu’aux Administrateurs et aux **Opérateurs de sauvegarde**, et n’a pas de rôle en lecture seule. Ajoutez le compte de l’agent aux Opérateurs de sauvegarde, dans PowerShell en administrateur, puis redémarrez l’agent :

```powershell
Add-LocalGroupMember -SID S-1-5-32-551 -Member "NT SERVICE\MonitorFlowAgent"
Restart-Service MonitorFlowAgent
```

`S-1-5-32-551` désigne les Opérateurs de sauvegarde sur tout Windows, quelle que soit sa langue (« Backup Operators » en anglais).

Sachez ce que cela donne : les Opérateurs de sauvegarde peuvent lire et restaurer n’importe quel fichier du serveur, au-delà de ses permissions, car c’est ainsi que travaillent les programmes de sauvegarde. L’agent ne s’en sert pas : il lance seulement son script fixe, qui lit le résumé et ne change rien, et ne reçoit aucune commande du serveur pour cela. Si c’est trop pour un serveur, ne mettez pas le contrôle sur celui-ci.

## Mise en place

1. Ouvrez « Parc », cliquez sur le serveur Windows, et restez sur l’onglet « Capteurs ».
2. Cliquez sur « Ajouter un contrôle » et tapez `windows backup` dans « Trouver un contrôle ».
3. Choisissez « Windows Server Backup », le « Contrôle d’application ».
4. Laissez « Ajouter les alertes recommandées » coché, puis cliquez sur « Ajouter le contrôle ».

Le contrôle tourne toutes les 10 minutes, avec 2 minutes pour répondre.

### Par l’API

```json
POST /api/v1/servers/{id}/sensor_configs
{
  "kind": "windows_backup",
  "interval_ms": 600000,
  "timeout_ms": 120000,
  "params": {},
  "default_alerts": true
}
```

`GET /api/v1/check-templates` liste chaque métrique et alerte de chaque type.

## Modifier l’alerte

Les alertes recommandées sont des alertes ordinaires, une par métrique. Pour donner un délai plus long à une sauvegarde hebdomadaire, modifiez l’alerte d’âge de son contrôle : ouvrez-la depuis son incident, cliquez sur « Modifier », et réglez « Avertissement à » et « Critique à » en secondes, comme 691 200 et 1 296 000 (8 jours et 15 jours). Par l’API, ajoutez une alerte avec le nom du travail en instance :

```json
POST /api/v1/servers/{id}/thresholds
{
  "metric": "monitorflow_windows_backup_job_success_age_seconds",
  "instance": "scheduled",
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
Critical: windows_backup_job_status scheduled is 2 on fs-1 (paris)
Warning: windows_backup_job_success_age_seconds scheduled is 100800 on fs-1 (paris)
Critical: windows_backup_up is 0 on fs-1 (paris)
```

Quand `windows_backup_up` vaut 0, son étiquette `reason` dit pourquoi, et son étiquette `error` donne les mots de Windows :

| `reason` | Que vérifier |
| --- | --- |
| `permission` | Le compte de l’agent n’est pas dans les Opérateurs de sauvegarde, ou l’agent n’a pas été redémarré ensuite : voir plus haut |
| `not_installed` | La fonctionnalité Windows Server Backup n’est pas installée : `Install-WindowsFeature Windows-Server-Backup` l’ajoute |
| `connect` | Windows Server Backup n’a pas répondu, comme son service moteur qui n’a pas pu démarrer |
| `timeout` | Pas de réponse en 2 minutes |
| `protocol` | Le script n’a pas pu tourner, ou a affiché ce qu’il ne devait pas |

Cliquez sur « Prendre en charge » sur la page de l’alerte, puis vérifiez :

1. **Les dernières exécutions :** `Get-WBJob -Previous 3` dans PowerShell, ou `wbadmin get versions`, et les messages de la console « Sauvegarde Windows Server ».
2. **Le journal d’événements :** « Journaux des applications et des services › Microsoft › Windows › Backup › Operational » donne les erreurs de chaque exécution.
3. **La cible :** un disque de sauvegarde plein, absent ou remplacé, ou un partage réseau dont le mot de passe a changé.
4. **La planification :** `Get-WBPolicy` l’affiche ; vide après une réinstallation tant qu’elle n’est pas refaite.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web et collez la commande affichée sur chaque serveur. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
