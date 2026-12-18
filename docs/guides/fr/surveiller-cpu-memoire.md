---
title: "Comment surveiller le processeur et la mémoire de serveurs Linux et Windows"
description: "Soyez alerté quand le processeur d’un serveur reste saturé ou que sa mémoire s’épuise, avec des seuils intégrés modifiables par serveur ou par site."
slug: surveiller-cpu-memoire
lang: fr
translation: monitor-cpu-memory
---

# Comment surveiller le processeur et la mémoire de serveurs Linux et Windows

Un serveur qui manque de processeur ou de mémoire s’arrête rarement d’un coup. Il ralentit, puis le noyau tue des processus, et le premier signe est un utilisateur qui trouve l’application lente. MonitorFlow mesure le processeur et la mémoire de chaque serveur dès que son agent se connecte.

## Pourquoi c’est important

Un processus en boucle, une fuite mémoire qui grossit pendant des jours, une sauvegarde aux heures chargées, une VM qui a trop peu de mémoire : tout finit pareil. Les temps de réponse grimpent, le swap se remplit et, sous Linux, l’OOM killer arrête un processus, parfois votre base de données. Un pic de quelques secondes est normal ; ce qu’il faut savoir, c’est quand il dure.

## Ce que MonitorFlow vérifie

Deux contrôles tournent sur chaque serveur, Linux comme Windows, sans rien ajouter. Le catalogue des contrôles les indique comme déjà actifs :

| Contrôle | Ce qu’il mesure | Alerte par défaut |
| --- | --- | --- |
| « Utilisation CPU » | Part des processeurs utilisée, au total et par cœur (`cpu_usage_ratio`), et sous Linux les charges moyennes | Avertissement quand l’utilisation CPU dépasse 90 % pendant 10 minutes. Pas de niveau critique |
| « Mémoire » | Mémoire disponible (`memory_available_ratio`) et swap | Avertissement quand la mémoire disponible passe sous 10 % pendant 5 minutes, critique sous 5 % |

La mémoire disponible est ce que les programmes peuvent obtenir sans swapper, comme la colonne `available` de `free` : le cache de pages ne compte pas comme utilisé.

Ces contrôles intégrés tournent toutes les minutes. Pour changer cette fréquence sur tout un site, ouvrez « Paramètres › Sites », puis « Alertes et contrôles » pour le site : sous « Ce qui est contrôlé », la ligne « Les contrôles intégrés tournent toutes les 1 min (intégré) sur chaque serveur de ce site. » propose d’autres fréquences. Pour un seul serveur, changez « Fréquence » en modifiant le contrôle, comme plus bas.

Le catalogue propose aussi « Processus tués faute de mémoire », non ajouté d’office. Il compte les lignes qui correspondent à `Out of memory|oom-kill` dans `/var/log/kern.log` : vous savez quand le noyau Linux a tué un processus, même si la mémoire semble normale une minute après.

## Mise en place

Le processeur et la mémoire n’ont besoin de rien. Pour ajouter le contrôle des processus tués faute de mémoire sur un serveur Linux :

1. Ouvrez « Parc », cliquez sur le serveur et restez sur son onglet « Capteurs ».
2. Choisissez « Ajouter un contrôle », tapez `mémoire` dans « Trouver un contrôle » et prenez « Processus tués faute de mémoire ». Le formulaire est prérempli.
3. Sous « Ajouter à », choisissez « Ce serveur seulement » ou « Chaque serveur de » suivi du site, puis « Ajouter le contrôle ».

Il lève un avertissement dès la première ligne correspondante écrite après son démarrage. `/var/log/kern.log` existe là où rsyslog l’écrit, comme sous Debian et Ubuntu, et l’utilisateur de l’agent doit faire partie du groupe `adm` pour le lire : voir [Comment surveiller les fichiers journaux](surveiller-fichiers-journaux.md). Les erreurs du noyau apparaissent aussi dans l’onglet « Journaux » du serveur, qui reçoit les avertissements et erreurs du journal systemd.

## Modifier l’alerte

Dans l’onglet « Capteurs » du serveur, ouvrez le menu de la ligne « Utilisation CPU » ou « Mémoire disponible » et choisissez « Modifier » : la page du capteur s’ouvre sur son formulaire « Configuration ». Réglez « Avertissement à » et « Critique à » en pourcentage (un champ vide supprime ce niveau), et « Pendant au moins » en minutes. Sous « Appliquer à », choisissez ce serveur seulement ou tous les serveurs du site (la valeur du site), puis « Enregistrer ». Pour un serveur de compilation qui tourne à plein exprès, montez l’avertissement à 98 % pendant 30 minutes, pour lui seul.

Pour tout un site, ouvrez « Paramètres › Sites », puis « Alertes et contrôles » pour le site, et utilisez « Modifier » sous « Quand alerter ». La valeur propre à un serveur l’emporte toujours sur celle du site.

Une alerte se résout quand la valeur revient 2 points au-delà du seuil : une valeur posée sur la limite ne l’ouvre et ne la ferme pas en boucle.

## Où part l’alerte

Les alertes s’affichent aussitôt dans « Supervision › Incidents » et sur la page du serveur. Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, pour un client ou pour un site. Une alerte critique que personne ne prend en charge en 15 minutes est aussi transmise aux administrateurs les plus proches, ou aux personnes désignées sur la page « Astreinte ».

## Quand l’alerte se déclenche

Le message donne la métrique, sa valeur en fraction de 1, le serveur et son site :

```
Warning: cpu_usage_ratio total is 0.96 on app-2 (paris)
Critical: memory_available_ratio is 0.04 on db-1 (paris)
```

Un avertissement qui s’aggrave envoie `Escalated to critical: …`, puis `Resolved: …` à la fin. Cliquez sur « Prendre en charge » sur la page de l’alerte pour signaler que vous vous en occupez, puis :

1. **Trouvez le processus.** `top` trié par processeur ou mémoire sous Linux, le Gestionnaire des tâches ou `Get-Process | Sort-Object CPU -Descending` sous Windows.
2. **Regardez la tendance.** Choisissez « Ouvrir le graphique » dans le menu de la ligne : une montée lente sur des jours évoque une fuite, une marche d’escalier une nouvelle tâche ou un déploiement.
3. **Consultez le noyau.** Sous Linux, `dmesg` ou l’onglet « Journaux » pour les OOM kills, et `free -h` pour le swap.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Collez ensuite sur chaque serveur la commande de « Paramètres › Ajouter des serveurs ». Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
