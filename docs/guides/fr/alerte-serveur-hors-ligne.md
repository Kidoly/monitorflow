---
title: "Comment être alerté quand un serveur tombe"
description: "Sachez en quelques minutes qu’un serveur Linux ou Windows n’envoie plus rien, sans rien configurer, et soyez prévenu par e-mail ou messagerie."
slug: alerte-serveur-hors-ligne
lang: fr
translation: server-down-alerts
---

# Comment être alerté quand un serveur tombe

Un serveur qui ne répond plus, c’est l’alerte que tout le monde attend, et pourtant la plus facile à manquer : personne ne regarde une machine qui marche, et une panne la nuit se découvre le matin, par un utilisateur. MonitorFlow vous prévient en quelques minutes, sans aucun contrôle à ajouter.

## Pourquoi c’est important

Un serveur tombe pour bien des raisons : un kernel panic, un disque plein qui arrête les services, un hôte privé de courant, un changement réseau, une VM suspendue par erreur. À chaque fois, ce qui tourne dessus s’arrête aussi. Sans alerte, vous l’apprenez par un ticket, une sauvegarde manquée ou un site qui ne s’affiche plus, souvent des heures plus tard.

## Ce que MonitorFlow vérifie

L’agent de chaque serveur garde une connexion ouverte vers le serveur central et se signale toutes les 30 secondes. Le serveur central surveille lui-même cette connexion :

- Un serveur sans contact depuis **plus de 5 minutes** ouvre une alerte **critique** : le serveur est hors ligne. L’alerte part du dernier contact, sa durée est donc celle de la vraie panne.
- Elle se résout d’elle-même quand l’agent se reconnecte.
- 5 minutes, c’est plus long qu’un redémarrage de l’agent, une mise à jour ou un redémarrage du serveur central : les opérations courantes ne déclenchent rien. Après un redémarrage du serveur central, les serveurs ont 5 minutes pour se reconnecter.
- Quand un site passe par un **relais** et que ce relais s’arrête, une seule alerte s’ouvre pour le relais, avec le nombre de serveurs qui ne peuvent plus se signaler derrière lui. Vous recevez un message, pas un par serveur.

C’est intégré. Chaque serveur ajouté à MonitorFlow en dispose, sous Linux comme sous Windows, et rien n’est à ouvrir sur le serveur : l’agent ne fait que des connexions sortantes.

## Mise en place

Il n’y a rien à ajouter. Pour vérifier que c’est actif sur un serveur :

1. Ouvrez « Parc » et cliquez sur le serveur.
2. Cliquez sur « Détails » en haut de sa page : « Alerte hors ligne » indique « Après 5 min sans nouvelles ».

Pour surveiller aussi un service de l’extérieur, et savoir quand il ne répond plus alors que l’agent tourne toujours, ajoutez un contrôle de port sur un autre serveur. Ouvrez cet autre serveur, choisissez « Ajouter un contrôle », prenez « Un port répond », puis saisissez le port et, dans « Adresse », le nom ou l’adresse IP du serveur à surveiller. Une alerte critique s’ouvre quand le port ne répond plus pendant une minute.

## Modifier l’alerte

Le délai de 5 minutes est fixe : un bon réglage par défaut est plus simple qu’une option. Ce que vous choisissez, c’est quelles machines sont surveillées :

- Sur la page du serveur, sous « Détails », l’interrupteur « Alerte hors ligne » la désactive, pour une machine que vous éteignez exprès, comme une VM de test. La désactivation ferme une alerte hors ligne déjà ouverte.
- Pour tout un site, ouvrez « Paramètres › Sites » : chaque site a son propre interrupteur, « Alerte après 5 min sans nouvelles ».
- Pour une intervention prévue, utilisez plutôt un silence : sur la page du serveur, « Mettre en silence » et une durée, ou, pour un site ou pour tout, « Nouveau silence » sur la page « Silences », qu’ouvre le compteur « En silence » en haut de chaque page. Pendant un silence, les alertes s’ouvrent et s’affichent toujours, mais personne n’est prévenu. Ce qui est encore ouvert à la fin est envoyé.

## Où part l’alerte

Les alertes s’affichent aussitôt dans « Supervision › Incidents » et sur la page du serveur. Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : une adresse e-mail, un webhook, ou un canal Slack, Teams ou Discord, pour tout, pour un client ou pour un site. « Envoyer un test » envoie aussitôt un message d’essai.

Plusieurs serveurs d’un site qui tombent ensemble sont envoyés dans un seul message. Une alerte critique que personne n’acquitte en 15 minutes est aussi transmise, en personne, aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ». Créez-y un planning d’astreinte et une relance pour choisir qui est prévenu, et quand.

## Quand l’alerte se déclenche

Le message ressemble à ceci, avec le serveur et son site :

```
Critical: web-1 (paris) is offline
```

Par e-mail, l’objet reprend cette ligne après `[MonitorFlow]`, et le corps contient un lien vers l’alerte. Quand le serveur revient, un second message indique `Resolved: web-1 (paris) is back online`.

Cliquez sur « Prendre en charge » sur la page de l’alerte pour signaler aux autres que vous vous en occupez. Vérifiez ensuite, dans cet ordre :

1. **La machine est-elle allumée ?** Faites un ping, ou ouvrez sa console dans votre hyperviseur ou votre cloud.
2. **L’agent tourne-t-il ?** Sous Linux, `systemctl status monitorflow-agent` et `journalctl -u monitorflow-agent`. Sous Windows, `Get-Service MonitorFlowAgent`, et le journal de l’agent dans `C:\ProgramData\MonitorFlow\agent\logs\agent.log`.
3. **Peut-il joindre le serveur central ?** L’agent a besoin des ports 7443 et 7445 du serveur central, ou de son relais. Un changement de pare-feu ou de DNS en est souvent la cause.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Collez ensuite sur chaque serveur la commande de « Paramètres › Ajouter des serveurs ». Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md) (en anglais).
