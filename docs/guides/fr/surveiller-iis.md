---
title: "Comment surveiller IIS"
description: "Soyez alerté quand le serveur web IIS s’arrête ou ne répond plus sur les ports 80 et 443 de vos serveurs Windows."
slug: surveiller-iis
lang: fr
translation: monitor-iis
---

# Comment surveiller IIS

IIS sert des sites, des intranets, des API et la partie web de nombreuses applications métier sous Windows Server. Quand il s’arrête, tous les sites du serveur tombent avec lui. MonitorFlow vérifie que le service IIS tourne et que ses ports répondent, et vous alerte sinon.

## Pourquoi c’est important

IIS s’arrête après une mise à jour ratée, une mauvaise configuration ou un redémarrage qui ne l’a pas relancé. Un port peut aussi cesser de répondre alors que le service tourne : liaison supprimée, règle de pare-feu. Les utilisateurs voient une erreur ou un délai dépassé ; vous l’apprenez quand ils appellent.

## Ce que MonitorFlow vérifie

Deux types de contrôles du catalogue couvrent IIS :

| Entrée du catalogue | Ce qu’elle vérifie | Alerte par défaut |
| --- | --- | --- |
| IIS actif | Le service `W3SVC` (World Wide Web Publishing Service) tourne | Critique après 1 minute |
| Le serveur web répond (HTTP) | Le port 80 accepte les connexions | Critique après 1 minute |
| Le serveur web répond (HTTPS) | Le port 443 accepte les connexions | Critique après 1 minute |

« IIS actif » crée le contrôle `service_w3svc`, dont l’alerte surveille `service_w3svc_active`, avec `W3SVC` comme instance. Un service en pause ou absent compte comme arrêté.

Les contrôles de port se connectent au port, par défaut sur le serveur lui-même (`127.0.0.1`), et le comptent comme joignable quand la connexion est acceptée. Ils s’appellent `port_80` et `port_443`, et leurs alertes surveillent `port_80_up` et `port_443_up`. Ils ne lisent ni la page ni le certificat : un site qui répond par une erreur passe quand même. Pour cela, voir [Comment tout surveiller avec votre propre script](surveiller-avec-votre-script.md).

Le contrôle « Une ligne dans un fichier journal » ne peut pas encore suivre les journaux propres à IIS, nommés d’après la date. Les erreurs qu’IIS écrit dans les journaux d’événements Système et Application peuvent, elles, être surveillées : voir [Comment surveiller le journal d’événements Windows](surveiller-journal-evenements-windows.md).

## Mise en place

L’agent a peut-être déjà vu IIS : en haut de l’onglet « Capteurs » du serveur, « Contrôles recommandés » indique alors « IIS is running » et ajoute en un clic le contrôle du service IIS, un contrôle des ports 80 et 443 quand ils écoutent, et un contrôle de site web sur `http://127.0.0.1/`, chacun avec son alerte. Le contrôle de site web passe sur toute réponse en dessous de 500 : un site lié à un nom d’hôte, qui répond 404 à cette adresse, ne déclenche pas d’alerte, alors qu’un 503, la réponse d’IIS quand un pool d’applications est arrêté, en déclenche une. Sinon, depuis un serveur Windows où l’agent est installé :

1. Ouvrez « Parc », cliquez sur le serveur et restez sur son onglet « Capteurs ».
2. Cliquez sur « Ajouter un contrôle ».
3. Dans « Trouver un contrôle », tapez `iis` et choisissez « IIS actif ». Le champ « Service » contient `W3SVC`.
4. Laissez « Lever une alerte critique en cas d’échec » activé. Sous « Ajouter à », choisissez « Ce serveur seulement » ou « Chaque serveur de » suivi de son site, puis cliquez sur « Ajouter le contrôle ».
5. Cliquez de nouveau sur « Ajouter un contrôle », tapez `https` et choisissez « Le serveur web répond (HTTPS) ». Gardez `443` dans « Port ». Si le site n’écoute que sur une adresse, saisissez-la dans « Adresse ». Ajoutez aussi le contrôle HTTP si vous servez le port 80.

Pour vérifier depuis l’extérieur, ajoutez le contrôle de port sur un autre serveur, avec le nom du serveur web dans « Adresse » : il détecte aussi un pare-feu qui bloque le port.

Pour tous les serveurs web d’un site, ouvrez « Paramètres › Sites », puis « Alertes et contrôles » pour ce site, et utilisez « Ajouter un contrôle ».

## Modifier l’alerte

Dans l’onglet « Capteurs » du serveur, ouvrez le menu de la ligne du contrôle et choisissez « Modifier ». Réglez « Alerte » sur critique ou avertissement, changez « Pendant au moins » (en minutes ; avec 0, l’alerte part dès la première mauvaise valeur), et choisissez sous « Appliquer à » si le réglage vaut pour ce serveur seulement ou pour tous les serveurs du site. Les réglages d’un site sont sous « Quand alerter », sur sa page « Alertes et contrôles ».

Pendant un redémarrage prévu, utilisez « Mettre en silence » sur la page du serveur.

## Où part l’alerte

Chaque alerte s’affiche dans « Supervision › Incidents ». Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site. Les alertes qui s’ouvrent en même temps sur un site, comme le service et ses ports, partent dans un seul message. Une alerte critique que personne ne prend en charge dans les 15 minutes est aussi transmise aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l’alerte se déclenche

Les messages ressemblent à ceci :

```
Critical: service_w3svc_active W3SVC is 0 on web-1 (paris)
Critical: port_443_up is 0 on web-1 (paris)
```

Par e-mail, l’objet reprend cette ligne après `[MonitorFlow]`, avec un lien vers l’alerte. Cliquez sur « Prendre en charge » sur la page de l’alerte, puis vérifiez :

1. **Le service** : `Get-Service W3SVC`. S’il est arrêté, `Start-Service W3SVC`, et cherchez pourquoi dans le journal d’événements Système.
2. **Le site et ses liaisons** dans le Gestionnaire des services Internet (IIS) : le site est-il démarré, sa liaison indique-t-elle toujours le port et le certificat ?
3. **Le pool d’applications** : un pool arrêté renvoie des erreurs alors que le port répond.
4. **Le pare-feu**, si seul le contrôle depuis un autre serveur échoue.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web, choisissez Windows, et lancez la ligne affichée dans PowerShell en tant qu’administrateur sur chaque serveur Windows. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
