---
title: "Comment surveiller les services Windows"
description: "Soyez alerté quand un service Windows s’arrête ou disparaît, comme Windows Update, le spouleur d’impression, le serveur DNS ou le service de temps."
slug: surveiller-services-windows
lang: fr
translation: monitor-windows-services
---

# Comment surveiller les services Windows

L’essentiel de ce que fait un serveur Windows tourne sous forme de services : serveur web, base de données, file d’impression, horloge, mises à jour. Quand l’un d’eux s’arrête, Windows ne prévient personne. MonitorFlow vérifie les services que vous choisissez et vous alerte quand l’un d’eux ne tourne plus.

## Pourquoi c’est important

Un service s’arrête après un plantage, une mise à jour ratée ou un mot de passe expiré sur son compte, et beaucoup ne redémarrent pas seuls. Le serveur répond toujours au ping : le premier signe vient souvent d’un utilisateur. L’impression ne marche plus, ou les mises à jour sont bloquées depuis des semaines.

## Ce que MonitorFlow vérifie

Le contrôle « Un service Windows tourne » interroge le gestionnaire de contrôle des services de Windows sur un service. Il utilise le **nom du service**, et non son nom complet : `W32Time`, et non « Temps Windows ». Dans la console Services, ce nom figure sous « Nom du service » dans les propriétés du service ; dans PowerShell, `Get-Service` l’affiche dans la colonne `Name`.

Le catalogue propose les services courants, nom déjà rempli :

| Entrée du catalogue | Nom du service |
| --- | --- |
| « Windows Update actif » | `wuauserv` |
| « Spouleur d’impression actif » | `Spooler` |
| « Serveur DNS actif » | `DNS` |
| « Temps Windows actif » | `W32Time` |
| « IIS actif » | `W3SVC` |
| « SQL Server actif » | `MSSQLSERVER` |
| « Active Directory actif » | `NTDS` |

Un service en pause compte comme arrêté. Un service absent, supprimé ou mal saisi, aussi : une erreur de nom déclenche une alerte au lieu de passer inaperçue.

Le contrôle porte le nom du service : pour `Spooler`, `service_spooler`, dont l’alerte surveille `service_spooler_active`, avec le nom du service comme instance. Par défaut, l’alerte est **critique** quand le service est arrêté depuis **1 minute**.

## Mise en place

L’agent regarde toutes les 5 minutes les services qui tournent sur son serveur. Pour IIS, SQL Server, Hyper-V, Active Directory et le serveur DNS, « Contrôles recommandés », en haut de l’onglet « Capteurs » du serveur, propose le contrôle de leur service, avec les autres contrôles dont chacun a besoin, en un clic ; le guide de chacun dit lesquels. Les autres services ne sont pas recommandés. Depuis un serveur où l’agent est installé :

1. Ouvrez « Parc », cliquez sur le serveur et restez sur son onglet « Capteurs ».
2. Cliquez sur « Ajouter un contrôle ».
3. Dans « Trouver un contrôle », tapez le service, par exemple `spouleur`.
4. Choisissez l’entrée. Dans « Service », vérifiez le nom, ou saisissez le vôtre pour le contrôle simple « Un service Windows tourne ».
5. Laissez activé « Lever une alerte critique en cas d’échec ».
6. Sous « Ajouter à », choisissez « Ce serveur seulement » ou « Chaque serveur de » son site, puis cliquez sur « Ajouter le contrôle ».

Pour tous les serveurs d’un site : « Paramètres › Sites », puis « Alertes et contrôles » pour ce site, et « Ajouter un contrôle » sous « Ce qui est contrôlé ».

## Modifier l’alerte

Dans l’onglet « Capteurs », ouvrez le menu de la ligne et choisissez « Modifier » :

- « Alerte » : critique ou avertissement quand le service s’arrête ;
- « Pendant au moins » : les minutes d’arrêt avant l’alerte ; 0 alerte dès la première mauvaise valeur ;
- « Appliquer à » : ce serveur seulement, ou tous les serveurs du site.

Pour un site, ces réglages sont sous « Quand alerter », sur sa page « Alertes et contrôles ».

## Où part l’alerte

Chaque alerte s’affiche dans « Supervision › Incidents ». Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site. Un même service arrêté sur plusieurs serveurs part dans un seul message. Une alerte critique non acquittée en 15 minutes est aussi transmise aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l’alerte se déclenche

Le message nomme le contrôle, le service, la valeur et le serveur avec son site :

```
Critical: service_spooler_active Spooler is 0 on print-1 (paris)
```

Par e-mail, l’objet reprend cette ligne après `[MonitorFlow]`, avec un lien vers l’alerte dans le corps. Quand le service tourne à nouveau, un second message suit : `Resolved: service_spooler_active Spooler on print-1 (paris)`.

Cliquez sur « Prendre en charge » sur la page de l’alerte, puis vérifiez :

1. **Son état** : `Get-Service Spooler` dans PowerShell. Arrêté, ou absent ?
2. **La cause de l’arrêt** : le journal Système contient les événements du gestionnaire de services, comme 7031 ou 7034 pour un arrêt inattendu. Pour être prévenu de ces erreurs aussi, voir [Comment surveiller le journal d’événements Windows](surveiller-journal-evenements-windows.md).
3. **Redémarrez-le** : `Start-Service Spooler`. S’il s’arrête encore, vérifiez son compte.

Pour ce qu’un service ne montre pas, comme la longueur d’une file, voir [Comment tout surveiller avec votre propre script](surveiller-avec-votre-script.md).

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web, choisissez Windows, et lancez la ligne affichée dans PowerShell en tant qu’administrateur sur chaque serveur Windows. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
