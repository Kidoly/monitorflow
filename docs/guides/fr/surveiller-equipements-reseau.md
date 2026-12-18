---
title: "Comment surveiller switchs, imprimantes, onduleurs et autres équipements réseau"
description: "Surveillez ce qui ne peut pas faire tourner l’agent : ping, ports TCP et UDP, et SNMP v1, v2c ou v3 pour les interfaces, le trafic, la batterie des onduleurs, les températures et les consommables d’imprimante, vérifiés depuis un relais du site ou le serveur central."
slug: surveiller-equipements-reseau
lang: fr
translation: monitor-network-devices
---

# Comment surveiller switchs, imprimantes, onduleurs et autres équipements réseau

Tout ne peut pas faire tourner l’agent MonitorFlow. Un switch, un routeur, une imprimante, un onduleur ou un NAS méritent quand même d’être surveillés, tout comme une adresse vue depuis ailleurs : une agence qui perd son lien paraît normale de l’intérieur et hors service depuis le serveur central. MonitorFlow les vérifie par le réseau, depuis le **relais de leur site** ou depuis le **serveur central**, et alerte comme pour un serveur.

## Pourquoi c’est important

Un port de switch qui tombe coupe les serveurs derrière lui ; un onduleur sur batterie vous laisse des minutes, pas des heures ; une imprimante sans toner arrête un bureau. Aucun ne prévient tout seul.

## Ce que MonitorFlow vérifie

| Contrôle | Ce qu’il mesure | Alerte par défaut |
| --- | --- | --- |
| **Ping** | Si l’adresse répond, l’aller-retour et la perte de paquets sur quelques pings | Critique après 2 minutes sans réponse, avertissement au-delà de 20 % de perte pendant 5 minutes |
| **Port TCP** | Si un port accepte les connexions | Critique quand il se ferme |
| **Port UDP** | Un serveur DNS ou NTP qui répond ; pour les autres ports, que l’équipement ne refuse pas le paquet | Critique quand il ne répond plus |
| **SNMP** | Temps de fonctionnement, interfaces actives ou non, trafic entrant et sortant, erreurs et rejets ; processeur, mémoire et stockage ; batterie de l’onduleur, autonomie et passage sur batterie ; températures ; consommables d’imprimante | Selon le type d’équipement, ci-dessous |

Un port UDP qui n’est ni DNS ni NTP n’a pas de réponse à attendre : MonitorFlow le dit disponible tant que l’équipement ne le refuse pas. Un port qui reste muet et un port bloqué par un pare-feu se ressemblent.

**Qui vérifie, et quoi ouvrir :** chaque contrôle d’un équipement s’exécute depuis la machine qu’indique son **« Vérifié depuis »** : le relais de son site, ou le serveur central. Cette machine envoie les pings, ouvre les connexions TCP et envoie les requêtes UDP et SNMP (SNMP sur le port UDP 161 de l’équipement, sauf si vous changez **« Port »**). Autorisez-les depuis l’adresse de cette machine sur tout pare-feu entre les deux, et dans la liste d’accès SNMP de l’équipement lui-même. L’équipement ne se connecte jamais à MonitorFlow pour ces contrôles.

## Ajouter un équipement

1. Dans **Parc**, cliquez sur **« Ajouter »**, puis sur **« Ajouter un équipement »**.
2. Donnez-lui un **« Nom »**, son **« Adresse »** (une adresse IP ou un nom DNS) et, si vous en avez plusieurs, son **« Site »**.
3. **« Vérifié depuis »** : le relais de son site est choisi quand il y en a un, marqué « (recommandé) ». Choisissez **« Le serveur central »** pour voir l’équipement depuis l’extérieur.
4. Laissez **« Le pinguer chaque minute et lever une alerte critique quand il ne répond plus »** activé pour un ping avec ses alertes.
5. Pour SNMP, activez **« Le surveiller en SNMP : trafic, état et ce que remonte ce type d’équipement »** et choisissez la **« Version »** :
   - **« SNMP v2c »**, par défaut, ou **« SNMP v1 (anciens équipements) »** : saisissez la **« Communauté »**.
   - **« SNMP v3 »** : saisissez l’**« Utilisateur »**, son **« Authentification »** (SHA-1, SHA-256, SHA-384, SHA-512 ou MD5) et son **« Chiffrement »** (AES-128, AES-256 ou AES-256 (Cisco)), et leurs mots de passe, de 8 caractères au moins.

   Cliquez ensuite sur **« Détecter »** : MonitorFlow demande à l’équipement ce qu’il remonte et choisit son **« Type d’équipement »**.
6. Cliquez sur **« Ajouter l’équipement »**.

L’équipement a sa propre page, avec ses contrôles, leurs valeurs et leurs alertes, et peut être mis en silence ou placé sur un tableau de bord comme un serveur. Il n’apparaît jamais hors ligne ni en attente d’un agent : ses contrôles disent ce qui ne va pas.

## Ce que reçoit chaque type d’équipement

Chaque type lève une alerte critique quand l’équipement ne répond plus en SNMP pendant 2 minutes. Ensuite :

| Type | Contrôles | Alertes |
| --- | --- | --- |
| Switch | SNMP, interfaces, températures | Un lien au-delà de 90 % en entrée ou en sortie pendant 10 minutes ; plus d’une erreur en entrée par seconde pendant 10 minutes ; au-delà de 70 °C, critique au-delà de 80 °C, pendant 5 minutes |
| Routeur | SNMP, interfaces, processeur, mémoire et stockage, températures | Celles du switch, et le processeur au-delà de 90 % pendant 10 minutes |
| Pare-feu | SNMP, interfaces, processeur, mémoire et stockage, températures | Celles du routeur, et la mémoire au-delà de 95 % pendant 10 minutes |
| NAS | SNMP, interfaces, processeur, mémoire et stockage, températures | Le processeur au-delà de 90 % et la mémoire au-delà de 95 %, pendant 10 minutes ; le stockage au-delà de 85 %, critique au-delà de 95 %, pendant 5 minutes ; les températures du switch |
| Onduleur | SNMP, batterie de l’onduleur | Critique sur batterie et quand la batterie est faible ; moins de 20 minutes d’autonomie, critique sous 10 |
| Imprimante | SNMP, consommables de l’imprimante | Un consommable sous 10 %, critique sous 2 % |
| Générique | SNMP, interfaces | Un lien au-delà de 90 % en entrée ou en sortie pendant 10 minutes |

Une interface inactive ne déclenche rien par défaut, puisque les ports inutilisés d’un switch le sont. Pour être prévenu quand un port précis tombe, ajoutez une alerte sur cette interface depuis la page de l’équipement.

Pour ajouter un contrôle plus tard, ouvrez l’onglet **« Capteurs »** de l’équipement et choisissez **« Ajouter un contrôle »** : **« Il répond au ping »**, **« Un port TCP répond »**, **« Un port UDP répond »**, ou une application comme une base de données, Redis ou un cluster Kubernetes, chacun avec son **« Vérifié depuis »**.

## Contrôles SNMP personnalisés

Tout ce que l’équipement répond d’autre en SNMP, comme les sessions d’un pare-feu ou l’état d’un RAID, se lit avec un contrôle personnalisé. Dans l’onglet **« Capteurs »** de l’équipement, sous **« Contrôles SNMP personnalisés »**, choisissez **« Ajouter un contrôle personnalisé »** : jusqu’à 10 canaux par contrôle, chacun un OID avec son nom, son unité et ses seuils, ou une table lue ligne par ligne. **« Tester »** lit l’équipement avant d’enregistrer. Les noms des objets et valeurs des fabricants (tables de correspondance, et fichiers MIB que vous chargez) sont dans **Paramètres › Tables de correspondance et MIB SNMP**.

## Changer les identifiants

Sur la page de l’équipement, ouvrez **« Détails »** : la ligne **SNMP** donne la version, l’utilisateur et le port, jamais un mot de passe. **« Modifier… »** les remplace ; un mot de passe ou une communauté laissés vides gardent ceux enregistrés. Un équipement ajouté sans SNMP propose **« Configurer SNMP… »** à cet endroit.

## Quand l’alerte se déclenche

- **Plus de réponse SNMP** : vérifiez la communauté ou les mots de passe v3, et que l’équipement accepte SNMP depuis le relais ou le serveur central.
- **Le ping échoue depuis le relais mais pas depuis le serveur central** (ou l’inverse) : le problème est sur le réseau entre les deux, pas sur l’équipement.
- **Sur batterie** : l’onduleur a perdu le secteur. Son autonomie restante dit combien de temps il vous reste.

## Le trafic de vos propres serveurs

Les serveurs avec l’agent mesurent aussi le trafic, les erreurs et les pertes de leurs propres interfaces réseau, sans rien ajouter : leur onglet **Capteurs** a une ligne par interface.
