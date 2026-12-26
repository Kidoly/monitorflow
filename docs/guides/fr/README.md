---
title: "Surveiller vos serveurs avec MonitorFlow"
description: "Des guides pas à pas pour surveiller bases de données, serveurs web, services Linux et Windows, disques et journaux avec MonitorFlow, et être alerté."
slug: guides
lang: fr
translation: guides
---

# Surveiller vos serveurs avec MonitorFlow

Chaque guide explique ce qui peut mal tourner, ce que MonitorFlow vérifie, comment ajouter le contrôle, à quoi ressemble l’alerte et quoi regarder en premier quand elle se déclenche. Tous partent d’un serveur où l’agent MonitorFlow est installé.

Les guides existent aussi [en anglais](../README.md).

## Passer à MonitorFlow

- [Passer de Zabbix ou Prometheus à MonitorFlow](venir-d-un-autre-outil.md) : Importez vos hôtes, contrôles, seuils, fenêtres de maintenance et canaux de notification depuis Zabbix ou Prometheus, prévisualisez ce qui est repris, puis installez l’agent.
- [Comment migrer de PRTG vers MonitorFlow](migrer-depuis-prtg.md) : Lisez vos équipements, capteurs, limites, fenêtres de maintenance et notifications PRTG, voyez ce qui sera repris, et créez en un clic les serveurs, contrôles, seuils, silences et canaux correspondants.

## Serveurs

- [Comment être alerté quand un serveur tombe](alerte-serveur-hors-ligne.md) : Sachez en quelques minutes qu’un serveur Linux ou Windows n’envoie plus rien, sans rien configurer, et soyez prévenu par e-mail ou messagerie.
- [Comment surveiller le processeur et la mémoire de serveurs Linux et Windows](surveiller-cpu-memoire.md) : Soyez alerté quand le processeur d’un serveur reste saturé ou que sa mémoire s’épuise, avec des seuils intégrés modifiables par serveur ou par site.
- [Comment surveiller l’espace disque de serveurs Linux et Windows](surveiller-espace-disque.md) : Soyez prévenu avant qu’un disque se remplisse et arrête vos services : alertes par disque à 85 % et 95 % d’office, et alertes de disque lent.
- [Comment surveiller les erreurs des fichiers journaux sous Linux et Windows](surveiller-fichiers-journaux.md) : Soyez alerté quand une erreur, un échec de connexion ou un motif choisi apparaît dans un fichier journal, et lisez les journaux système de vos serveurs au même endroit.
- [Comment tout surveiller avec votre propre script (Bash ou PowerShell)](surveiller-avec-votre-script.md) : Transformez n’importe quel script shell ou PowerShell en contrôle avec alerte : codes de sortie pour OK, avertissement et critique, et lignes nom=valeur en métriques.
- [Comment surveiller switchs, imprimantes, onduleurs et autres équipements réseau](surveiller-equipements-reseau.md) : Surveillez ce qui ne peut pas faire tourner l’agent : ping, ports TCP et UDP, et SNMP v1, v2c ou v3 pour les interfaces, le trafic, la batterie des onduleurs, les températures et les consommables d’imprimante, vérifiés depuis un relais du site ou le serveur central.
- [Comment trouver ce qui est sur votre réseau](analyser-le-reseau.md) : Analysez une plage d’adresses depuis le serveur central ou un relais, voyez quelles machines peuvent recevoir l’agent et quels équipements surveiller, et ajoutez-les en un clic. Une analyse peut tourner chaque jour et dire ce qui est nouveau.
- [Comment lancer des scripts sur vos serveurs et automatiser les correctifs](lancer-des-scripts-et-automatiser.md) : Gardez vos scripts shell et PowerShell dans MonitorFlow, lancez-les sur un serveur, un service métier ou un site entier, tout de suite ou cette nuit, lisez la sortie de chaque serveur, et lancez-les tout seuls quand un incident s’ouvre.
- [Comment dessiner une carte de votre réseau en direct](dessiner-des-cartes-reseau.md) : Obtenez la carte d’un site ou d’un client dessinée à partir de vos relais, de vos dépendances et des voisins LLDP et CDP de vos switchs, colorée par les incidents, arrangée à la main sur votre plan et affichée sur un écran mural.
- [Comment voir quelles adresses et applications utilisent votre bande passante (NetFlow, sFlow, IPFIX)](surveiller-flux-reseau.md) : Recevez NetFlow, sFlow ou IPFIX de vos routeurs, pare-feu et switchs sur un relais ou le serveur central, voyez les plus grosses adresses, applications et interfaces dans le temps, et soyez alerté quand une adresse en utilise trop.
- [Comment savoir de quoi est fait chaque serveur et ce qu’il fait tourner](inventaire-materiel-et-logiciel.md) : Voyez le modèle, le numéro de série, les processeurs, la mémoire, les disques, les cartes réseau, le BIOS, les logiciels installés, les services, les fonctionnalités Windows et les licences de chaque serveur, trouvez les serveurs qui ont un vieil OpenSSL, suivez les changements dans le temps et exportez-les en CSV.
- [Ajouter un dépôt de paquets : Docker, GitLab ou le vôtre](ajouter-un-depot-de-paquets.md) : Ajoutez à MonitorFlow le dépôt apt ou dnf d’un éditeur en quelques clics, ou n’importe quel autre avec son adresse et sa clé de signature, et choisissez si les serveurs y téléchargent directement ou par le miroir.
- [Exclure des paquets des mises à jour](exclure-des-paquets-des-mises-a-jour.md) : Laissez un noyau, une base de données ou une application à sa version quand MonitorFlow met à jour vos serveurs Linux et Windows : des exclusions par site, par serveur et par campagne, sans rien écrire sur les serveurs.
- [Installer depuis Docker, GitLab ou votre propre dépôt](ajouter-des-depots-de-paquets.md) : Ajoutez un dépôt apt ou dnf à côté de ceux de la distribution sur un serveur Linux ou sur tout un site, avec sa propre clé de signature et un identifiant si besoin, voyez où il est en place, et retirez-le.
- [Comment voir vos agents, vulnérabilités et alertes Wazuh dans MonitorFlow](wazuh.md) : Connectez Wazuh avec un compte en lecture seule : trouvez les serveurs sans agent Wazuh, soyez alerté quand un agent s’arrête ou qu’une alerte de sécurité grave arrive, et lisez les vulnérabilités de chaque serveur à côté de sa supervision.
- [Comment voir quels contrôles manquent à un serveur](controles-recommandes.md) : Laissez l’agent trouver les services, ports et partages réseau de chaque serveur, ajoutez en un clic les contrôles qu’il leur faut depuis la page du serveur, et choisissez à quelle fréquence les agents regardent.

## Bases de données

- [Comment surveiller PostgreSQL](surveiller-postgresql.md) : Suivez les connexions, transactions longues, verrous, cache et réplication de PostgreSQL, et soyez alerté quand il ne répond plus, avec le contrôle PostgreSQL prêt à l’emploi de MonitorFlow.
- [Comment surveiller MySQL et MariaDB](surveiller-mysql-mariadb.md) : Suivez les connexions, requêtes lentes, le buffer pool InnoDB et la réplication de MySQL et MariaDB, et soyez alerté quand la base ne répond plus, avec le contrôle prêt à l’emploi de MonitorFlow.
- [Comment surveiller Redis](surveiller-redis.md) : Suivez la mémoire, les évictions, les clients, les instantanés et la réplication de Redis, et soyez alerté quand il ne répond plus, avec le contrôle Redis prêt à l’emploi de MonitorFlow.
- [Comment surveiller MongoDB](surveiller-mongodb.md) : Soyez alerté quand MongoDB s’arrête ou n’accepte plus de connexions sur un serveur Linux, avec les contrôles du service mongod et du port 27017 de MonitorFlow.
- [Comment surveiller SQL Server](surveiller-sql-server.md) : Suivez les connexions, lots de requêtes, la durée de vie des pages, les blocages, la taille des bases et des journaux et les réplicas Always On de SQL Server, et soyez alerté quand il ne répond plus, avec le contrôle prêt à l’emploi de MonitorFlow.

## Sauvegardes

- [Comment surveiller les sauvegardes restic](surveiller-restic.md) : Sachez pour chaque travail de sauvegarde restic quand date son dernier succès, combien de temps il a pris et ce qu’il a ajouté, et soyez alerté quand une sauvegarde est trop ancienne ou s’arrête, avec le contrôle restic prêt à l’emploi de MonitorFlow.
- [Comment surveiller les sauvegardes Borg](surveiller-borg.md) : Sachez si la dernière sauvegarde Borg s’est terminée, quand date son dernier succès, combien de temps elle a pris et ce qu’elle a ajouté, et soyez alerté quand une sauvegarde s’arrête en route ou est trop ancienne, avec le contrôle borg prêt à l’emploi de MonitorFlow.
- [Comment surveiller Proxmox Backup Server](surveiller-proxmox-backup-server.md) : Sachez pour chaque VM, conteneur et hôte sauvegardé sur Proxmox Backup Server si sa dernière sauvegarde a réussi, quand date son dernier succès, combien de temps elle a pris et sa taille, et suivez ses travaux de synchronisation et de vérification, avec le contrôle pbs prêt à l’emploi de MonitorFlow.
- [Comment surveiller Windows Server Backup](surveiller-windows-server-backup.md) : Sachez si la dernière sauvegarde Windows Server Backup a réussi, quand le serveur a été sauvegardé pour la dernière fois et combien de temps cela a pris, et soyez alerté quand une sauvegarde échoue ou est trop ancienne, avec le contrôle windows_backup prêt à l’emploi de MonitorFlow.
- [Comment surveiller Veeam Backup & Replication](surveiller-veeam-backup-replication.md) : Sachez pour chaque travail Veeam si sa dernière exécution a réussi, quand date son dernier succès, combien de temps il a pris et ce qu’il a écrit, et soyez alerté quand un travail échoue ou est trop ancien, avec le contrôle veeam prêt à l’emploi de MonitorFlow.
- [Comment surveiller Veeam Agent pour Linux](surveiller-veeam-agent-pour-linux.md) : Sachez pour chaque travail Veeam Agent pour Linux si sa dernière sauvegarde a réussi, quand date son dernier succès, combien de temps elle a pris et ce qu’elle a transféré, et soyez alerté quand une sauvegarde échoue ou est trop ancienne, avec le contrôle veeam_agent prêt à l’emploi de MonitorFlow.

## Web et virtualisation

- [Comment surveiller nginx](surveiller-nginx.md) : Soyez alerté quand nginx s’arrête, quand les ports 80 et 443 ne répondent plus ou quand son journal d’erreurs signale des erreurs critiques, sur chaque serveur Linux.
- [Comment surveiller Apache](surveiller-apache.md) : Soyez alerté quand le serveur web Apache s’arrête ou que les ports 80 et 443 ne répondent plus, sous Debian, Ubuntu, RHEL et Rocky.
- [Comment surveiller un site web en HTTPS](surveiller-site-web-https.md) : Sachez quand votre site ne répond plus comme il le devrait : son code de statut, le texte de la page, son temps de réponse, ses redirections et l’expiration de son certificat.
- [Comment surveiller Docker](surveiller-docker.md) : Suivez chaque conteneur Docker ou Podman : s’il tourne, ses redémarrages, son contrôle de santé, si son image n’est pas à jour, son processeur et sa mémoire, et soyez alerté quand le moteur ou un conteneur s’arrête.
- [Comment surveiller une application Java (JMX, Tomcat, Kafka)](surveiller-java-jmx.md) : Suivez la heap, le ramasse-miettes, les threads et les interblocages d’une JVM, les connecteurs de Tomcat et les partitions d’un broker Kafka via Jolokia, et soyez alerté quand elle manque de mémoire ou ne répond plus, avec le contrôle Java prêt à l’emploi de MonitorFlow.
- [Comment surveiller Kubernetes](surveiller-kubernetes.md) : Suivez un cluster Kubernetes par son API avec un jeton en lecture seule : les nœuds et leurs conditions, les pods qui ne tournent pas ou redémarrent, les déploiements sans assez de réplicas prêts, les volume claims en attente et les jobs en échec, avec les nœuds, les namespaces et les charges de travail du cluster listés sur sa page.
- [Comment surveiller Proxmox VE](surveiller-proxmox-ve.md) : Surveillez un nœud ou un cluster Proxmox VE via son API : quorum, nœuds en ligne, processeur et mémoire de chaque nœud, occupation de chaque stockage, erreurs de haute disponibilité et VM censées tourner, avec un jeton en lecture seule.
- [Comment surveiller VMware vSphere et Hyper-V](surveiller-vmware-hyper-v.md) : Surveillez les hôtes, clusters, machines virtuelles et banques de données d’un vCenter, d’un hôte ESXi ou d’un hôte Hyper-V, soyez alerté des hôtes déconnectés, des banques de données pleines et des vieux instantanés, et reliez chaque machine virtuelle à son serveur.
- [Comment surveiller les machines virtuelles AWS, Azure et Google Cloud](surveiller-aws-azure.md) : Surveillez les instances EC2 d’un compte AWS, les machines virtuelles d’un abonnement Azure et les instances Compute Engine d’un projet Google Cloud : leur état, leurs contrôles d’état, leur processeur, leur réseau et leurs disques, avec des identifiants en lecture seule, et reliez chacune à son serveur.

## Services Linux

- [Comment surveiller SSH et fail2ban sous Linux](surveiller-ssh-fail2ban.md) : Soyez alerté quand le serveur SSH s’arrête, que le port 22 ne répond plus, que fail2ban cesse de bannir ou que les échecs de connexion s’accumulent sur un serveur Linux.
- [Comment surveiller cron et les tâches planifiées sous Linux](surveiller-cron.md) : Soyez alerté quand cron s’arrête sur un serveur Linux, et quand une tâche nocturne, comme une sauvegarde, n’a pas produit son résultat à temps.
- [Comment surveiller la synchronisation de l’heure (NTP) sous Linux et Windows](surveiller-synchronisation-heure.md) : Soyez alerté quand chrony, systemd-timesyncd ou le service de temps Windows s’arrête, et quand l’horloge d’un serveur dérive trop, avant l’échec des connexions et des certificats.
- [Comment surveiller Postfix sous Linux](surveiller-postfix.md) : Soyez alerté quand Postfix s’arrête, que le port 25 ne répond plus ou que la file d’attente grossit, pour que le courrier de vos serveurs et applications continue de partir.
- [Comment surveiller les partages de fichiers NFS et SMB](surveiller-partages-nfs-smb.md) : Soyez alerté quand un serveur de fichiers ne répond plus en NFS ou SMB, que son service s’arrête, ou qu’un partage monté sur un client Linux se remplit.

## Windows

- [Comment surveiller les services Windows](surveiller-services-windows.md) : Soyez alerté quand un service Windows s’arrête ou disparaît, comme Windows Update, le spouleur d’impression, le serveur DNS ou le service de temps.
- [Comment surveiller IIS](surveiller-iis.md) : Soyez alerté quand le serveur web IIS s’arrête ou ne répond plus sur les ports 80 et 443 de vos serveurs Windows.
- [Comment surveiller les contrôleurs de domaine Active Directory](surveiller-active-directory.md) : Surveillez vos contrôleurs de domaine : Active Directory, serveur DNS, LDAP sur le port 389, service de temps Windows et erreurs du journal Système, avec des alertes.
- [Comment surveiller les erreurs du journal d’événements Windows](surveiller-journal-evenements-windows.md) : Soyez alerté quand Windows écrit un événement critique ou d’erreur dans le journal Système ou Application, sur un serveur ou tout un site.
- [Comment surveiller le Bureau à distance (RDP)](surveiller-bureau-a-distance.md) : Soyez alerté quand le Bureau à distance ne répond plus sur le port 3389 ou que son service s’arrête, sur vos serveurs Windows.

## Administration

- [Comment se connecter à MonitorFlow avec votre propre fournisseur d’identité](connexion-avec-votre-fournisseur.md) : Laissez vos collègues se connecter à MonitorFlow avec les comptes et le second facteur qu’ils ont déjà : OpenID Connect (Entra ID, Google, Keycloak, authentik) ou un annuaire LDAP en TLS.
- [Comment se connecter à MonitorFlow avec authentik](connexion-avec-authentik.md) : Branchez MonitorFlow sur authentik en OpenID Connect : le fournisseur et l’application côté authentik, le fournisseur côté MonitorFlow, les rôles donnés par les groupes et les erreurs courantes.
- [Comment recevoir les alertes MonitorFlow sur votre téléphone](alertes-sur-votre-telephone.md) : Installez MonitorFlow sur l’écran d’accueil de votre téléphone, recevez des notifications push pendant l’astreinte, et prenez en charge ou mettez en silence une alerte en deux gestes, sans store ni service extérieur.
- [Comment utiliser votre abonnement Claude pour l’IA de MonitorFlow](utiliser-votre-abonnement-claude.md) : Laissez l’IA diagnostiquer vos alertes et proposer des corrections avec l’abonnement Claude que vous payez déjà (Pro, Max) : une commande sur le serveur central, pas de clé d’API, les mêmes approbations qu’avec toute IA.
- [Comment vérifier que personne n’a modifié le journal d’audit de MonitorFlow](verifier-le-journal-d-audit.md) : Vérifiez que chaque entrée du journal d’audit est restée telle qu’elle a été écrite, sur la page Journal d’audit, par une commande ou par l’API, et gardez un hash ailleurs pour voir plus tard si des entrées ont disparu.
