---
title: "Comment surveiller les contrôleurs de domaine Active Directory"
description: "Surveillez vos contrôleurs de domaine : Active Directory, serveur DNS, LDAP sur le port 389, service de temps et erreurs du journal Système."
slug: surveiller-active-directory
lang: fr
translation: monitor-active-directory
---

# Comment surveiller les contrôleurs de domaine Active Directory

Quand un contrôleur de domaine tombe, les ouvertures de session échouent, les stratégies de groupe ne s'appliquent plus et la résolution de noms casse. Avec deux contrôleurs, le second masque souvent la panne jusqu'à ce qu'il tombe à son tour. MonitorFlow vérifie les services dont dépend un contrôleur et vous alerte quand l'un d'eux s'arrête.

## Pourquoi c'est important

Un contrôleur de domaine repose sur les services de domaine Active Directory, le DNS pour que les clients le trouvent, LDAP pour les applications, et une horloge juste, car Kerberos refuse les tickets dès que les horloges divergent de quelques minutes. Chacun peut s'arrêter après une mise à jour ou un redémarrage, et les utilisateurs n'en voient que les effets : « mon mot de passe ne marche pas ».

## Ce que MonitorFlow vérifie

Une entrée du catalogue par élément, à ajouter sur chaque contrôleur :

| Entrée du catalogue | Ce qu'elle vérifie | Alerte par défaut |
| --- | --- | --- |
| Active Directory actif | Le service `NTDS` tourne | Critique après 1 minute |
| Serveur DNS actif | Le service `DNS` tourne | Critique après 1 minute |
| LDAP répond | Le port 389 accepte les connexions | Critique après 1 minute |
| Temps Windows actif | Le service `W32Time` tourne | Critique après 1 minute |
| Erreurs du journal d’événements Système | Événements critiques et d'erreur du journal Système | Avertissement à chaque nouvelle erreur |

Les contrôles de service s'appellent `service_ntds`, `service_dns` et `service_w32time` ; leurs alertes surveillent `service_ntds_active` et ainsi de suite, avec le nom du service comme instance. Un service absent ou en pause compte comme arrêté. `port_389` se connecte au port 389 du serveur (alerte sur `port_389_up`). `eventlog_system` compte les nouveaux événements critiques et d'erreur (alerte sur `eventlog_system_matches`).

Le contrôle du service de temps indique qu'il tourne, pas l'écart de l'horloge.

## Mise en place

1. Ouvrez « Parc », cliquez sur le contrôleur, restez sur l'onglet « Capteurs » et cliquez sur « Ajouter un contrôle ».
2. Dans « Trouver un contrôle », tapez `active directory` et choisissez « Active Directory actif » : le champ « Service » contient `NTDS`.
3. Laissez « Lever une alerte critique en cas d’échec » activé, choisissez « Ce serveur seulement » sous « Ajouter à », puis « Ajouter le contrôle ».
4. Faites de même pour « Serveur DNS actif », « LDAP répond », « Temps Windows actif » et « Erreurs du journal d’événements Système ».

Si vos contrôleurs ont leur propre site dans MonitorFlow, ajoutez les contrôles une fois pour tous : « Paramètres › Sites », puis « Alertes et contrôles » pour ce site, et « Ajouter un contrôle ». Un contrôleur ajouté plus tard au site les reçoit aussi.

Pour savoir si les clients joignent LDAP, ajoutez aussi « LDAP répond » sur un serveur membre, avec le nom du contrôleur dans « Adresse ».

## Modifier l'alerte

Dans l'onglet « Capteurs », ouvrez le menu de la ligne et choisissez « Modifier ». Réglez « Alerte » (critique ou avertissement), « Pendant au moins » (en minutes ; 0 alerte dès la première mauvaise valeur) et « Appliquer à » (ce serveur ou tout le site). Pour un site, ces réglages sont sous « Quand alerter ».

Si le contrôle du journal est trop bavard, augmentez son « Pendant au moins » : l'alerte ne s'ouvre que si les erreurs continuent.

## Où part l'alerte

Chaque alerte s'affiche dans « Supervision › Incidents ». Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site. Un même contrôle en échec sur plusieurs contrôleurs part dans un seul message. Une alerte critique non acquittée en 15 minutes est aussi transmise aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l'alerte se déclenche

```
Critical: service_ntds_active NTDS is 0 on dc-1 (paris)
Critical: port_389_up is 0 on dc-1 (paris)
Warning: eventlog_system_matches is 2 on dc-1 (paris)
```

Par e-mail, l'objet reprend cette ligne après `[MonitorFlow]`, avec un lien vers l'alerte. Cliquez sur « Prendre en charge », puis vérifiez :

1. **Les services** : `Get-Service NTDS, DNS, W32Time`, et `Start-Service` pour celui qui s'est arrêté.
2. **La santé du contrôleur** : `dcdiag` et `repadmin /replsummary` montrent les tests en échec et les erreurs de réplication.
3. **L'horloge** : `w32tm /query /status` indique la source de temps et la dernière synchronisation.
4. **Les journaux** : Système, Service d'annuaire et Serveur DNS dans l'Observateur d'événements.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l'interface web, choisissez Windows, et lancez la ligne affichée dans PowerShell en tant qu'administrateur sur chaque serveur Windows. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l'agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
