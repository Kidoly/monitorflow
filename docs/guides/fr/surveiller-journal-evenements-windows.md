---
title: "Comment surveiller les erreurs du journal d’événements Windows"
description: "Soyez alerté quand Windows écrit un événement critique ou d’erreur dans le journal Système ou Application, sur un serveur ou tout un site."
slug: surveiller-journal-evenements-windows
lang: fr
translation: monitor-windows-event-log
---

# Comment surveiller les erreurs du journal d’événements Windows

Windows consigne ce qui ne va pas dans ses journaux d’événements : un service planté, un disque qui signale des secteurs défectueux, une mise à jour en échec. Personne ne lit l’Observateur d’événements chaque matin : ces erreurs y attendent qu’on cherche la cause d’une panne. MonitorFlow vous prévient quand une nouvelle erreur est écrite.

## Pourquoi c’est important

Beaucoup de pannes s’annoncent. Un contrôleur de disque consigne des erreurs pendant des jours avant qu’un volume ne disparaisse. Un service qui plante puis redémarre seul ne laisse qu’un événement. Être prévenu dès l’écriture de l’erreur vous permet d’agir avant la panne.

## Ce que MonitorFlow vérifie

Le contrôle « Windows journalise une erreur » compte les nouveaux événements **critiques** et **d’erreur** d’un journal. Le catalogue propose deux entrées où le journal est déjà indiqué :

| Entrée du catalogue | Journal |
| --- | --- |
| « Erreurs du journal d’événements Système » | `System` : services, pilotes, disques, noyau |
| « Erreurs du journal d’événements Application » | `Application` : applications et leurs services |

Fonctionnement :

- Seuls les événements écrits après le démarrage du contrôle comptent. L’historique déjà présent dans le journal ne compte pas : ajouter le contrôle ne déclenche donc pas d’alerte pour les erreurs du mois dernier.
- À chaque passage, l’agent compte les événements correspondants écrits depuis le précédent. Le contrôle porte le nom du journal, par exemple `eventlog_system`, et son alerte surveille `eventlog_system_matches`, le nombre de nouvelles erreurs.
- Par défaut, l’alerte est un **avertissement** dès la première nouvelle erreur, et se résout quand un passage n’en trouve aucune.
- L’agent lit `Application` et `System` par défaut. Un autre journal, comme `Microsoft-Windows-TaskScheduler/Operational`, doit d’abord figurer dans `event_channels`, sous `[sensors]` dans le fichier `agent.toml` du serveur, agent redémarré : ce qu’il peut lire se décide sur le serveur lui-même.

Les événements sont comptés, pas copiés, et les journaux Windows ne s’affichent pas encore dans l’onglet « Journaux » : l’alerte dit combien d’erreurs sont arrivées, l’Observateur d’événements dit lesquelles.

## Mise en place

Depuis un serveur Windows où l’agent est installé :

1. Ouvrez « Parc », cliquez sur le serveur et restez sur son onglet « Capteurs ».
2. Cliquez sur « Ajouter un contrôle », tapez `event` dans « Trouver un contrôle » et choisissez « Erreurs du journal d’événements Système » : le champ « Journal d’événements » contient `System`.
3. Laissez activé « Lever un avertissement en cas d’échec ». Sous « Ajouter à », choisissez « Ce serveur seulement » ou « Chaque serveur de » son site, puis cliquez sur « Ajouter le contrôle ».
4. Ajoutez de même « Erreurs du journal d’événements Application » si vous voulez les deux.

Pour tous les serveurs Windows d’un site : « Paramètres › Sites », puis « Alertes et contrôles » pour ce site, et « Ajouter un contrôle ».

## Modifier l’alerte

Dans l’onglet « Capteurs », ouvrez le menu de la ligne et choisissez « Modifier » :

- « Alerte » : avertissement ou critique sur une erreur ;
- « Pendant au moins » : 0 alerte dès la première erreur ; quelques minutes, et l’alerte ne s’ouvre que si les erreurs continuent d’un passage à l’autre, ce qui calme un journal où une erreur isolée est courante ;
- « Appliquer à » : ce serveur seulement, ou tous les serveurs du site.

Pour un site, ces réglages sont sous « Quand alerter », sur sa page « Alertes et contrôles ».

Commencez par le journal Système, d’ordinaire plus calme, et ajoutez le journal Application là où ses erreurs ont un sens.

## Où part l’alerte

Chaque alerte s’affiche dans « Supervision › Incidents ». Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site. Un même contrôle en alerte sur plusieurs serveurs part dans un seul message. Un avertissement est signalé une fois ; une alerte critique non acquittée en 15 minutes est aussi transmise aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l’alerte se déclenche

Le message donne le nombre de nouvelles erreurs et le serveur avec son site :

```
Warning: eventlog_system_matches is 3 on app-1 (paris)
```

Par e-mail, l’objet reprend cette ligne après `[MonitorFlow]`, avec un lien vers l’alerte. Cliquez sur « Prendre en charge » sur la page de l’alerte, puis :

1. Ouvrez l’**Observateur d’événements** sur le serveur, ou lancez `Get-WinEvent -FilterHashtable @{LogName='System'; Level=1,2} -MaxEvents 20` dans PowerShell pour les derniers événements critiques et d’erreur.
2. Regardez la **source** et l’**ID de l’événement** : ils désignent le service, le pilote ou l’application en cause.
3. Pour un service arrêté, ajoutez un contrôle qui vérifie qu’il tourne : voir [Comment surveiller les services Windows](surveiller-services-windows.md).

Pour des fichiers journaux texte plutôt que des journaux d’événements, voir [Comment surveiller les fichiers journaux](surveiller-fichiers-journaux.md).

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web, choisissez Windows, et lancez la ligne affichée dans PowerShell en tant qu’administrateur sur chaque serveur Windows. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
