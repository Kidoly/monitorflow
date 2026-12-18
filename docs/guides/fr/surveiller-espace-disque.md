---
title: "Comment surveiller l’espace disque de serveurs Linux et Windows"
description: "Soyez prévenu avant qu’un disque se remplisse et arrête vos services : alertes par disque à 85 % et 95 % d’office, et alertes de disque lent."
slug: surveiller-espace-disque
lang: fr
translation: monitor-disk-space
---

# Comment surveiller l’espace disque de serveurs Linux et Windows

Un disque plein est la panne la plus courante que personne n’a vue venir, alors qu’elle s’annonçait depuis des semaines. MonitorFlow surveille chaque disque de chaque serveur dès que son agent se connecte, et vous prévient tant qu’il reste de la marge pour agir.

## Pourquoi c’est important

Quand un disque se remplit, les bases de données n’écrivent plus, des journaux se perdent, les mises à jour échouent à mi-chemin et des services refusent de démarrer. La cause est souvent lente : journaux sans rotation, vieilles sauvegardes, images de conteneurs. Rien ne casse avant que le tout dernier bloc soit utilisé.

Un disque peut aussi être lent plutôt que plein : un disque qui faiblit, une baie de stockage surchargée. Tout ce qui tourne dessus attend.

## Ce que MonitorFlow vérifie

Deux contrôles tournent sur chaque serveur, sans rien ajouter. Le catalogue des contrôles les indique comme déjà actifs :

| Contrôle | Ce qu’il mesure | Alerte par défaut |
| --- | --- | --- |
| « Espace disque » | Espace utilisé sur chaque disque (`disk_used_ratio`, comme `df`), et les inodes quand le système de fichiers en limite le nombre | Avertissement au-delà de 85 % de remplissage pendant 5 minutes, critique au-delà de 95 % |
| « Activité des disques » | L’occupation de chaque disque (« Occupation du disque ») et le temps qu’il met à répondre à une lecture ou une écriture (« Attente du disque », `diskio_wait_seconds`) | Avertissement quand l’attente moyenne d’un disque dépasse 200 ms pendant 10 minutes |

Sous Linux, chaque système de fichiers monté compte comme un disque, partages réseau (NFS, SMB) compris ; `tmpfs`, `proc`, `overlay` et autres pseudo-systèmes sont ignorés. Un partage qui ne répond plus est sauté pour ce tour au lieu de bloquer les autres. Sous Windows, chaque lecteur fixe doté d’une lettre est surveillé (`C:\`, `D:\`).

## Mise en place

Il n’y a rien à ajouter : les alertes s’appliquent à chaque disque de chaque serveur dès sa connexion. Ouvrez « Parc », cliquez sur le serveur : son onglet « Capteurs » a une ligne par disque, et la colonne « Règle » indique quand chacun déclenche une alerte.

## Modifier l’alerte

Les valeurs par défaut conviennent rarement à tous les disques : un volume de données de 2 To à 85 % garde 300 Go libres, un `/boot` de 1 Go à 85 % est presque plein.

1. Dans l’onglet « Capteurs » du serveur, ouvrez le menu de la ligne du disque, comme « Disque utilisé /var », et choisissez « Modifier » : la page du disque s’ouvre sur son formulaire « Configuration ».
2. Réglez « Avertissement à » et « Critique à » en pourcentage, et « Pendant au moins » en minutes.
3. Sous « Appliquer à », choisissez ce disque seulement (« ce capteur uniquement (/var) »), tous les disques du serveur, ou tous les serveurs du site (la valeur par défaut du site). Une valeur propre à un disque l’emporte sur celle de tous les disques.
4. « Enregistrer ».

Pour ne plus être alerté sur un disque, comme un volume de travail fait pour se remplir, choisissez « Désactiver… » dans le menu de sa ligne. Pour tout un site, ouvrez « Paramètres › Sites », puis « Alertes et contrôles » pour le site, et utilisez « Modifier » sous « Quand alerter ».

L’alerte de disque lent se règle de la même façon sur les lignes « Occupation du disque », une par périphérique comme « Occupation du disque sda » : leur « Modifier » ouvre la règle sur l’attente moyenne. Un disque occupé qui répond vite n’est pas un problème : il n’y a donc pas d’alerte sur l’occupation.

Une alerte se résout quand la valeur repasse 2 points sous son seuil : un disque qui reste à 85 % n’ouvre et ne ferme donc pas l’alerte en boucle.

## Être prévenu avant qu’un disque soit plein

Un seuil dit qu’un disque est presque plein, pas quand il le sera. Sur la page « Alertes et contrôles » d’un site, « Quand alerter » propose « Avertir 3 jours avant qu’un disque soit plein » : d’après la tendance de chaque disque sur une journée, un avertissement 3 jours avant qu’il atteigne 100 %, et une alerte critique 1 jour avant. « Ajouter » l’active pour chaque serveur du site ; « Non merci » retire la proposition. Pour un seul disque, choisissez « Le moment où elle atteindra une valeur » sous « Alerter sur » dans son formulaire « Modifier ».

## Où part l’alerte

Les alertes s’affichent aussitôt dans « Supervision › Incidents » et sur la page du serveur. Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, pour un client ou pour un site. Une alerte critique que personne ne prend en charge en 15 minutes est aussi transmise aux administrateurs les plus proches, ou aux personnes désignées sur la page « Astreinte ».

## Quand l’alerte se déclenche

Le message donne le disque, son remplissage en fraction de 1, le serveur et son site :

```
Warning: disk_used_ratio /var is 0.87 on web-1 (paris)
Escalated to critical: disk_used_ratio /var is 0.96 on web-1 (paris)
```

Cliquez sur « Prendre en charge » sur la page de l’alerte pour signaler que vous vous en occupez, puis cherchez ce qui a grossi :

- **Linux** : `df -h` et `df -i` (un disque peut manquer d’inodes avec de l’espace libre), puis `sudo du -xh --max-depth=1 /var | sort -h` pour trouver les plus gros dossiers. Les suspects habituels sont `/var/log`, le journal systemd (`journalctl --disk-usage`), les anciens noyaux, les caches de paquets et les images de conteneurs.
- **Windows** : les paramètres de stockage, ou `Get-ChildItem -Recurse | Sort-Object Length -Descending | Select-Object -First 20` dans le dossier suspect, et les journaux d’IIS ou de SQL Server s’ils tournent sur la machine.
- **Un disque lent** : `iostat -x 5` sous Linux montre quel périphérique attend, et l’hyperviseur ou la baie de stockage dit généralement pourquoi.

Le graphique de la ligne (« Ouvrir le graphique » dans son menu) montre à quelle vitesse le disque s’est rempli, ce qui distingue un journal qui s’emballe d’une croissance lente.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Collez ensuite sur chaque serveur la commande de « Paramètres › Ajouter des serveurs ». Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
