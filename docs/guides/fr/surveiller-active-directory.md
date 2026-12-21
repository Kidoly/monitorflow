---
title: "Comment surveiller les contrôleurs de domaine Active Directory"
description: "Surveillez vos contrôleurs de domaine : Active Directory, serveur DNS, LDAP sur le port 389, service de temps Windows et erreurs du journal Système, avec des alertes."
slug: surveiller-active-directory
lang: fr
translation: monitor-active-directory
---

# Comment surveiller les contrôleurs de domaine Active Directory

Quand un contrôleur de domaine tombe, les ouvertures de session échouent, les stratégies de groupe ne s’appliquent plus et la résolution de noms casse. Avec deux contrôleurs, le second masque souvent la panne jusqu’à ce qu’il tombe à son tour. MonitorFlow vérifie les services dont dépend un contrôleur de domaine et vous alerte quand l’un d’eux s’arrête.

## Pourquoi c’est important

Un contrôleur de domaine repose sur les services de domaine Active Directory, le DNS pour que les clients le trouvent, LDAP pour les applications, et une horloge juste, car Kerberos refuse les tickets dès que les horloges divergent de quelques minutes. Chacun peut s’arrêter après une mise à jour ou un redémarrage, et les utilisateurs n’en voient que les effets : « mon mot de passe ne marche pas ».

## Ce que MonitorFlow vérifie

Le catalogue a une entrée pour chaque élément, à ajouter sur chaque contrôleur de domaine :

| Entrée du catalogue | Ce qu’elle vérifie | Alerte par défaut |
| --- | --- | --- |
| Active Directory actif | Le service `NTDS` tourne | Critique après 1 minute |
| Serveur DNS actif | Le service `DNS` tourne | Critique après 1 minute |
| LDAP répond | Le port 389 accepte les connexions | Critique après 1 minute |
| Temps Windows actif | Le service `W32Time` tourne | Critique après 1 minute |
| Erreurs du journal d’événements Système | Les événements critiques et d’erreur écrits dans le journal Système | Avertissement à chaque nouvelle erreur |

Les contrôles de service portent le nom du service : `service_ntds`, `service_dns` et `service_w32time`, dont les alertes surveillent `service_ntds_active` et ainsi de suite, avec le nom du service comme instance. Un service absent ou en pause compte comme arrêté. Le contrôle de port, `port_389`, se connecte au port 389 du serveur et son alerte surveille `port_389_up`. Le contrôle du journal d’événements, `eventlog_system`, compte les nouveaux événements critiques et d’erreur et son alerte surveille `eventlog_system_matches`.

Le contrôle du service de temps Windows indique que le service tourne, pas l’écart de l’horloge.

## Mise en place

L’agent a peut-être déjà vu le contrôleur de domaine : en haut de l’onglet « Capteurs » du serveur, « Contrôles recommandés » indique alors « Active Directory is running » et ajoute en un clic les contrôles de **Active Directory actif**, **LDAP répond** et **Temps Windows actif** ; quand le serveur DNS tourne aussi, « A DNS server is running » ajoute **Serveur DNS actif** et un contrôle du port 53. Chacun vient avec son alerte. Le contrôle du journal d’événements n’est pas recommandé : ajoutez-le comme ci-dessous. Sinon, depuis un contrôleur de domaine où l’agent est installé :

1. Ouvrez **Parc**, cliquez sur le serveur et restez sur son onglet **Capteurs**.
2. Cliquez sur **« Ajouter un contrôle »**, tapez `active directory` dans **« Trouver un contrôle »** et choisissez **Active Directory actif**. Le champ **« Service »** contient `NTDS`.
3. Laissez **« Lever une alerte critique en cas d’échec »** activé, choisissez **« Ce serveur seulement »** sous **« Ajouter à »**, puis cliquez sur **« Ajouter le contrôle »**.
4. Faites de même pour **Serveur DNS actif**, **LDAP répond**, **Temps Windows actif** et **Erreurs du journal d’événements Système**.

Si vos contrôleurs de domaine ont leur propre site dans MonitorFlow, ajoutez les contrôles une fois pour tous : ouvrez **Paramètres › Sites**, puis **« Alertes et contrôles »** pour ce site, et utilisez **« Ajouter un contrôle »** sur cette page. Chaque contrôleur de domaine ajouté plus tard au site les reçoit aussi.

Pour savoir si les clients joignent LDAP, ajoutez aussi **LDAP répond** sur un serveur membre, avec le nom ou l’adresse du contrôleur de domaine dans **« Adresse »**.

## Modifier l’alerte

Dans l’onglet **Capteurs** du serveur, ouvrez le menu de la ligne du contrôle et choisissez **« Modifier »**. Réglez **« Alerte »** sur critique ou avertissement, changez **« Pendant au moins »** (le nombre de minutes que doit durer le problème ; avec 0, l’alerte part dès la première mauvaise valeur), et choisissez sous **« Appliquer à »** si le réglage vaut pour ce serveur seulement ou pour chaque serveur du site. Pour un site, les mêmes réglages sont sous **« Quand alerter »**, sur sa page **« Alertes et contrôles »**.

Si le contrôle du journal d’événements est trop bavard, augmentez son **« Pendant au moins »** : l’alerte ne s’ouvre alors que si les erreurs continuent d’arriver.

## Où part l’alerte

Chaque alerte s’affiche dans **Supervision › Incidents**. Pour être prévenu, ajoutez un canal dans **Paramètres › Notifications** : e-mail, webhook, Slack, Teams ou Discord, pour tout, pour un client ou pour un site. Un même contrôle en échec sur plusieurs contrôleurs de domaine est envoyé ensemble, en un seul message. Une alerte critique que personne ne prend en charge en 15 minutes est aussi transmise aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page **Astreinte**.

## Quand l’alerte se déclenche

Les messages ressemblent à ceci :

```
Critical: service_ntds_active NTDS is 0 on dc-1 (paris)
Critical: port_389_up is 0 on dc-1 (paris)
Warning: eventlog_system_matches is 2 on dc-1 (paris)
```

Par e-mail, l’objet reprend cette ligne après `[MonitorFlow]`, avec un lien vers l’alerte. Cliquez sur **« Prendre en charge »** sur la page de l’alerte, puis vérifiez :

1. **Les services** : `Get-Service NTDS, DNS, W32Time` dans PowerShell, et `Start-Service` pour celui qui s’est arrêté.
2. **La santé du contrôleur de domaine** : `dcdiag` et `repadmin /replsummary` montrent les tests en échec et les erreurs de réplication.
3. **L’horloge** : `w32tm /query /status` indique la source de temps et la dernière synchronisation.
4. **Les journaux d’événements** : le journal Système, et les journaux Service d’annuaire et Serveur DNS dans l’Observateur d’événements.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite **Paramètres › Ajouter des serveurs** dans l’interface web, choisissez Windows, et lancez la ligne affichée dans PowerShell en tant qu’administrateur sur chaque serveur Windows. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
