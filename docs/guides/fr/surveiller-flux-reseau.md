---
title: "Comment voir quelles adresses et applications utilisent votre bande passante (NetFlow, sFlow, IPFIX)"
description: "Recevez NetFlow, sFlow ou IPFIX de vos routeurs, pare-feu et switchs sur un relais ou le serveur central, voyez les plus grosses adresses, applications et interfaces dans le temps, et soyez alerté quand une adresse en utilise trop."
slug: surveiller-flux-reseau
lang: fr
translation: monitor-traffic-flows
---

# Comment voir quelles adresses et applications utilisent votre bande passante (NetFlow, sFlow, IPFIX)

SNMP vous dit qu’un lien est plein. Les flux réseau vous disent **qui** le remplit et **avec quoi** : les adresses, les applications (HTTPS, SMB, RDP…) et les interfaces. Les routeurs, pare-feu et beaucoup de switchs les exportent en NetFlow, sFlow ou IPFIX ; MonitorFlow les reçoit sur le **relais du site** ou sur le **serveur central**.

## Pourquoi c’est important

Un lien d’agence saturé ralentit tout le monde, et le graphe de l’interface dit seulement « plein ». Une sauvegarde lancée au mauvais moment, un poste qui synchronise un disque en ligne ou une machine compromise qui envoie des données se ressemblent en SNMP et se distinguent très bien dans les flux.

## Ce que MonitorFlow montre

| Vue | Ce qu’elle dit |
| --- | --- |
| **Totaux** | Le débit moyen et le volume de la période |
| **Graphe** | Les 5 plus grosses sources, destinations, applications, protocoles ou interfaces dans le temps, empilés, et le reste |
| **Sources et destinations** | Les adresses qui ont le plus envoyé et reçu |
| **Applications** | Le protocole et le port du service, nommés quand ils sont connus : `tcp/443` est HTTPS |
| **Protocoles** | TCP, UDP, ICMP, GRE… |
| **Interfaces d’entrée et de sortie** | Les interfaces de l’équipement, nommées par sa vérification SNMP des interfaces |

Cliquez sur une adresse pour ne voir que son trafic dans toutes les vues. Les périodes vont de 1 heure à 30 jours. Chaque minute est gardée 48 heures, puis chaque heure 31 jours.

NetFlow v5 et v9, IPFIX et sFlow v5 sont lus. Quand l’équipement échantillonne (1 paquet sur 1 000 par exemple), MonitorFlow multiplie par le taux qu’il annonce : les chiffres sont ce qui est passé sur le lien.

## L’activer

1. Ajoutez le routeur, le pare-feu ou le switch comme équipement s’il ne l’est pas encore (voir [équipements réseau](surveiller-equipements-reseau.md)). Sa vérification SNMP des interfaces nomme ses interfaces dans les flux.
2. Ouvrez la page de l’équipement, onglet **« Flux »**.
3. **« Reçus par »** : le relais de son site est choisi s’il y en a un, sinon le serveur central. **« Adresse source »** : seulement si l’équipement exporte depuis une autre adresse que la sienne, comme une interface de bouclage.
4. Cliquez sur **« Recevoir les flux »**.
5. Sur l’équipement, exportez les flux vers l’adresse de ce relais (ou du serveur central), sur le port UDP **2055** (NetFlow), **6343** (sFlow) ou **4739** (IPFIX). Chaque port accepte tous les formats.

Les relais et le serveur central reçoivent tous deux des flux. Chacun n’ouvre ces ports que tant qu’au moins un équipement est réglé pour lui envoyer ses flux, et n’accepte que les datagrammes venant des adresses de ces équipements. C’est l’équipement qui envoie à MonitorFlow, pas l’inverse : ouvrez donc l’UDP de l’équipement vers celui qui reçoit.

- **Un relais :** autorisez l’UDP 2055, 6343 et 4739 depuis les équipements sur le pare-feu du relais lui-même et sur tout pare-feu entre les deux. Le relais envoie ensuite ses totaux au serveur central par son lien chiffré habituel : rien de plus à ouvrir.
- **Le serveur central :** l’installation Docker publie l’UDP 2055, 6343 et 4739 sur l’hôte. Autorisez-les dans le pare-feu de l’hôte et dans tout pare-feu entre les équipements et le serveur central.

Les ports se règlent dans la section `[flows]` de `relay.toml` et de `server.toml` (`netflow_port`, `sflow_port`, `ipfix_port` ; 0 en désactive un). Avec l’installation Docker, `NETFLOW_PORT`, `SFLOW_PORT` et `IPFIX_PORT` dans son `.env` changent le côté hôte. [Flux réseau](https://github.com/Kidoly/monitorflow/blob/main/docs/network-flows.md) liste tous les ports qu’utilise MonitorFlow (en anglais).

La première minute apparaît environ une minute après le début de l’envoi.

## Être alerté

Sous les vues, **« Alerte sur une adresse »** ajoute une alerte : **« Au-dessus de (Mbit/s) »** et **« Pendant (minutes) »**, 100 et 5 sauf si vous les changez, puis **« Ajouter l’alerte »**. Elle ouvre un incident quand une adresse, quelle qu’elle soit, envoie ou reçoit plus que ce débit pendant toute la durée. C’est un seuil de l’équipement, sur la métrique « Trafic d’une adresse » : vous pouvez le modifier, le mettre en silence ou ajouter un niveau critique dans l’onglet **« Capteurs »** comme les autres.

## Quand rien n’apparaît

- **« Rien reçu pour l’instant »** : vérifiez sur l’équipement que l’exportateur vise l’adresse du relais ou du serveur central que nomme **« Reçus par »**, sur l’un des trois ports, et qu’aucun pare-feu entre les deux ne bloque l’UDP.
- **Une autre adresse** : certains équipements exportent depuis une interface de bouclage ou d’administration. Indiquez-la comme **« Adresse source »** (**« Modifier »** dans l’onglet **« Flux »**).
- **Interfaces affichées « ifIndex 7 »** : l’équipement n’a pas de vérification SNMP des interfaces, ou elle n’a pas encore tourné.
- **En venant de PRTG** : l’importeur liste les capteurs NetFlow, sFlow et IPFIX avec ce rappel ; activez plutôt les Flux sur chaque équipement.
