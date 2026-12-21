---
title: "Comment surveiller Veeam Agent pour Linux"
description: "Sachez pour chaque travail Veeam Agent pour Linux si sa dernière sauvegarde a réussi, quand date son dernier succès, combien de temps elle a pris et ce qu’elle a transféré, et soyez alerté quand une sauvegarde échoue ou est trop ancienne, avec le contrôle veeam_agent prêt à l’emploi de MonitorFlow."
slug: surveiller-veeam-agent-pour-linux
lang: fr
translation: monitor-veeam-agent-for-linux
---

# Comment surveiller Veeam Agent pour Linux

Un Veeam Agent pour Linux qui sauvegarde seul, sans serveur de sauvegarde Veeam, n’est regardé par personne. Le disque du dépôt a été démonté, le mot de passe du partage réseau a changé, la cible est pleine, le service Veeam n’a pas redémarré après une mise à jour : la seule trace est une ligne de `veeamconfig session list` sur le serveur lui-même. MonitorFlow interroge Veeam Agent lui-même toutes les 10 minutes, et vous prévient quand la dernière sauvegarde d’un travail a échoué ou est trop ancienne.

## Pourquoi c’est important

Un Veeam Agent pour Linux autonome montre ses résultats sur le serveur où il tourne, dans sa console `veeam` et sa commande `veeamconfig`, et nulle part ailleurs. Une sauvegarde échouée y attend que quelqu’un se connecte. Une sauvegarde absente ne se voit nulle part : quand le service Veeam est arrêté ou que la planification du travail est désactivée, aucune sauvegarde ne tourne et rien n’échoue. Ce qui compte est ce que Veeam garde pour chaque travail : sa dernière session, comment elle s’est terminée, et quand s’est terminée la dernière qui a réussi.

## Quel contrôle utiliser

- **Veeam Agent géré par Veeam Backup & Replication**, ou qui sauvegarde vers l’un de ses dépôts : ses travaux sont des travaux du serveur de sauvegarde. Utilisez-y le contrôle `veeam`, voir [Comment surveiller Veeam Backup & Replication](surveiller-veeam-backup-replication.md).
- **Veeam Agent pour Linux seul**, qui sauvegarde vers un disque local, un partage réseau ou une autre cible sans serveur de sauvegarde : utilisez le contrôle `veeam_agent` ci-dessous, sur le serveur lui-même.
- **Veeam Agent pour Windows seul** n’a pas de commande qui liste ses sessions, donc MonitorFlow ne le lit pas. Faites-le sauvegarder vers un dépôt Veeam Backup & Replication, où le contrôle `veeam` le lit, ou surveillez son événement 190, écrit à la fin de chaque travail de sauvegarde, dans son journal d’événements `Veeam Agent` : voir [Comment surveiller les erreurs du journal d’événements Windows](surveiller-journal-evenements-windows.md).

## Ce que MonitorFlow vérifie

### Le contrôle veeam_agent

L’entrée « Veeam Agent pour Linux » du catalogue (un « Contrôle d’application », sous « Sauvegardes ») a été testée avec Veeam Agent pour Linux 6.3. Toutes les 10 minutes, l’agent lance la commande de Veeam elle-même, sans rien à remplir :

```
veeamconfig job list
veeamconfig session list
veeamconfig session info --id {...}
```

la dernière pour la dernière session de chaque travail et sa dernière session réussie, qui donnent leurs heures à la seconde et ce que la sauvegarde a transféré. Il n’analyse jamais de journal. `veeamconfig` affiche des tableaux, pas du JSON : le contrôle vérifie leurs en-têtes de colonnes et le nombre de sessions qui les termine, et si une version les affiche autrement, il le dit avec `protocol` plutôt que de lire de fausses valeurs.

Chaque travail de `veeamconfig job list` est un **travail de sauvegarde**, nommé comme Veeam l’affiche, par exemple `SystemBackup`, avec les étiquettes `type` (comme `FileLevel` ou `VolumeLevel`) et `repository` (le nom du dépôt dans Veeam). Seules les sessions de sauvegarde comptent, et une session encore en cours compte une fois terminée. Une session arrêtée à la main se termine en `Failed`.

Les métriques portent le nom du contrôle, `veeam_agent` par défaut :

| Métrique | Ce que c’est |
| --- | --- |
| `monitorflow_veeam_agent_up` | 1 quand `veeamconfig` a répondu ; 0 avec les étiquettes `reason` et `error` |
| `monitorflow_veeam_agent_jobs` | Le nombre de travaux de Veeam Agent |
| `monitorflow_veeam_agent_job_status` | 0 : la dernière session du travail a réussi ; 1 : elle s’est terminée avec des avertissements ; 2 : elle a échoué, l’étiquette `error` portant la commande qui montre pourquoi |
| `monitorflow_veeam_agent_job_success_age_seconds` | Les secondes écoulées depuis la fin de la dernière session réussie du travail |
| `monitorflow_veeam_agent_job_duration_seconds` | La durée de la dernière session du travail |
| `monitorflow_veeam_agent_job_written_bytes` | Ce que la dernière session réussie a transféré, compté par Veeam |

Avec « Ajouter les alertes recommandées » coché, ces alertes viennent avec lui :

| Métrique | Avertissement | Critique | Pendant |
| --- | --- | --- | --- |
| `monitorflow_veeam_agent_up` (Veeam Agent répond) | Aucun | Sous 1 | 30 minutes |
| `monitorflow_veeam_agent_job_success_age_seconds` | Au-delà de 93 600 (26 heures) | Au-delà de 180 000 (50 heures) | Tout de suite |
| `monitorflow_veeam_agent_job_status` | 1 ou plus | 2 | Tout de suite |
| `monitorflow_veeam_agent_job_status`, absence de données | Après 1 jour | Aucun | |

L’alerte d’âge convient à un travail quotidien : une nuit manquée donne un avertissement, deux une alerte critique. L’alerte d’état avertit quand la dernière session s’est terminée avec des avertissements, est critique dès qu’elle a échoué, et se résout avec la suivante qui réussit.

**Un travail qui n’a jamais tourné**, comme un serveur sans aucun travail, n’a ni état ni âge : aucune alerte de sauvegarde ne peut se déclencher pour lui. Après avoir ajouté le contrôle, regardez sa ligne dans l’onglet « Capteurs » : elle doit dire quand chaque travail a réussi pour la dernière fois.

## Donner l’accès à l’agent

`veeamconfig` est un lien vers un programme Veeam que seuls `root` et le groupe `veeam` peuvent lancer. Ajoutez l’utilisateur de l’agent à ce groupe, puis redémarrez l’agent :

```sh
sudo usermod -aG veeam monitorflow
sudo systemctl restart monitorflow-agent
```

Sachez ce que cela donne : selon Veeam, les membres du groupe `veeam` peuvent lancer toutes les commandes `veeamconfig`, ce qui comprend lancer des sauvegardes, restaurer des fichiers et modifier des travaux. L’agent ne s’en sert pas : il lance seulement les trois commandes ci-dessus, qui lisent et ne changent rien, et ne reçoit aucune commande du serveur pour cela. Si c’est trop pour un serveur, ne mettez pas le contrôle sur celui-ci.

## Mise en place

1. Ouvrez « Parc », cliquez sur le serveur Linux, et restez sur l’onglet « Capteurs ».
2. Cliquez sur « Ajouter un contrôle » et tapez `veeam` dans « Trouver un contrôle ».
3. Choisissez « Veeam Agent pour Linux », le « Contrôle d’application ».
4. Laissez « Ajouter les alertes recommandées » coché, puis cliquez sur « Ajouter le contrôle ».

Le contrôle tourne toutes les 10 minutes, avec 2 minutes pour répondre.

### Par l’API

```json
POST /api/v1/servers/{id}/sensor_configs
{
  "kind": "veeam_agent",
  "interval_ms": 600000,
  "timeout_ms": 120000,
  "params": {},
  "default_alerts": true
}
```

`GET /api/v1/check-templates` liste chaque métrique et alerte de chaque type.

## Modifier l’alerte

Les alertes recommandées sont des alertes ordinaires, une par métrique. Pour donner un délai plus long à un travail hebdomadaire, modifiez l’alerte d’âge de son contrôle : ouvrez-la depuis son incident, cliquez sur « Modifier », et réglez « Avertissement à » et « Critique à » en secondes, comme 691 200 et 1 296 000 (8 jours et 15 jours). Par l’API, ajoutez une alerte avec le nom du travail en instance, qui ne vaut que pour ce travail :

```json
POST /api/v1/servers/{id}/thresholds
{
  "metric": "monitorflow_veeam_agent_job_success_age_seconds",
  "instance": "SystemBackup",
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
Critical: veeam_agent_job_status SystemBackup is 2 on web-1 (paris)
Warning: veeam_agent_job_success_age_seconds SystemBackup is 100800 on web-1 (paris)
Critical: veeam_agent_up is 0 on web-1 (paris)
```

Quand l’état d’un travail vaut 2, son étiquette `error` donne la commande qui montre pourquoi, comme ``the session failed: `veeamconfig session log --id {...}` shows why``. Quand `veeam_agent_up` vaut 0, son étiquette `reason` dit pourquoi, et son étiquette `error` donne les détails :

| `reason` | Que vérifier |
| --- | --- |
| `permission` | L’utilisateur de l’agent n’est pas dans le groupe `veeam`, ou l’agent n’a pas été redémarré ensuite : voir plus haut |
| `not_installed` | `veeamconfig` n’est ni dans `/usr/bin` ni dans `/usr/local/bin` : Veeam Agent pour Linux n’est pas installé |
| `timeout` | Pas de réponse en 2 minutes |
| `protocol` | `veeamconfig` a échoué, avec son message, ou a affiché un tableau que le contrôle ne connaît pas |

Cliquez sur « Prendre en charge » sur la page de l’alerte, puis vérifiez :

1. **Les dernières sessions :** `sudo veeamconfig session list --7` liste celles des 7 derniers jours.
2. **Pourquoi l’une a échoué :** `sudo veeamconfig session log --id {...}`, avec l’ID que donne l’étiquette `error`.
3. **Le dépôt :** `sudo veeamconfig repository list` ; un disque démonté ou plein, ou un partage réseau dont le mot de passe a changé.
4. **Le service :** `systemctl status veeamservice`. Tant qu’il est arrêté, aucune sauvegarde planifiée ne tourne et rien n’échoue : seule l’alerte d’âge prévient.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web et collez la commande affichée sur chaque serveur. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
