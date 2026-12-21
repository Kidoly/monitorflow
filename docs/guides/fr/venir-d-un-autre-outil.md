---
title: "Passer de Zabbix ou Prometheus à MonitorFlow"
description: "Importez vos hôtes, contrôles, seuils, fenêtres de maintenance et canaux de notification depuis Zabbix ou Prometheus, prévisualisez ce qui est repris, puis installez l’agent."
slug: venir-d-un-autre-outil
lang: fr
translation: move-from-another-tool
---

# Passer de Zabbix ou Prometheus à MonitorFlow

Changer d’outil de supervision veut souvent dire tout ressaisir : des centaines d’hôtes, leurs contrôles, des seuils ajustés au fil des années, les maintenances et qui est prévenu. MonitorFlow lit plutôt la configuration de votre outil actuel, vous montre ce qu’il sait faire de la même façon, ce qu’il fait autrement et ce qu’il ne sait pas faire, et ne crée rien avant votre confirmation. Vos serveurs n’ont ensuite besoin que de l’agent MonitorFlow, et l’ancien outil peut continuer de tourner jusqu’à ce que vous l’arrêtiez.

## Ce qui est repris

| Dans votre outil actuel | Dans MonitorFlow |
| --- | --- |
| Hôtes, cibles | Serveurs en attente de leur agent, avec leur nom, leurs adresses et leur système. Un hôte sans agent, seulement pingé ou interrogé en SNMP, devient un équipement, vérifié depuis un relais du site ou le serveur central |
| Éléments, jobs de collecte, sondes | Contrôles : services, ports TCP et UDP, pings, motifs dans les journaux, sites web, SNMP, bases de données, Docker, Java, Kubernetes, Veeam et VMware ; processeur, mémoire, disques et trafic réseau sont déjà mesurés sur chaque serveur |
| Déclencheurs, règles d’alerte | Alertes avec niveaux d’avertissement et critique, durée avant alerte et marge de rétablissement |
| Dépendances des déclencheurs | Dépendances : ce qui est derrière quoi |
| Maintenances, silences, intervalles de mise en sourdine | Silences pour les périodes ponctuelles, fenêtres de maintenance pour les récurrentes |
| Règles de découverte réseau | Analyses du réseau du site |
| Services et SLA | Services métier, avec l’objectif du SLA |
| Types de média et médias des utilisateurs, destinataires | Canaux de notification e-mail, webhook, Slack, Teams et Discord |

Chaque ligne de l’aperçu est dans l’une de trois listes :

- **Pareil dans MonitorFlow** : la correspondance est exacte.
- **Approché** : MonitorFlow fait quelque chose de proche, et la ligne dit en quoi il diffère. Un scénario web de plusieurs étapes devient par exemple un contrôle de site web de sa première page, et un élément DNS un contrôle que le serveur DNS répond, sans comparer l’enregistrement.
- **Ne peut pas être repris** : la ligne dit pourquoi, avec l’expression ou la clé d’origine, pour que vous décidiez quoi en faire.

## Importer depuis Zabbix

Il vous faut un compte administrateur Zabbix. Zabbix 5.0 et plus récent est pris en charge (exports de 5.0 à 7.4).

**Par son API** (recommandé : elle inclut les maintenances, les services et qui est prévenu) :

1. Dans Zabbix, allez dans **Utilisateurs › Jetons API** et créez un jeton pour un utilisateur Super admin.
2. Dans MonitorFlow, allez dans **Paramètres › Venir d’un autre outil**. Sous **Depuis quel outil ?** choisissez **Zabbix**, et sous **Votre configuration** choisissez **API**.
3. Saisissez l’**Adresse** de l’interface web de Zabbix (comme `https://zabbix.example.com`) et le **Jeton d’API**, puis **Lire et prévisualiser**.

MonitorFlow ne fait que lire dans Zabbix et ne garde pas le jeton.

**Par des fichiers d’export** : dans Zabbix, sélectionnez vos hôtes sous **Collecte de données › Hôtes** et choisissez **Exporter** (YAML, XML ou JSON). Exportez de même les modèles qu’ils utilisent et vos types de média, puis envoyez tous les fichiers ensemble. Les exports ne contiennent ni maintenances, ni services, ni médias des utilisateurs : les silences, les fenêtres de maintenance, les services métier et les destinataires des canaux e-mail ne viennent que par l’API.

La ligne sous le formulaire dit dans quel site vont les serveurs et dans quel fuseau horaire sont lues les heures des maintenances, puisque Zabbix ne dit pas le sien : **Modifier** permet d’en choisir d’autres.

Ce qui correspond à quoi :

- Les éléments processeur, mémoire, système de fichiers et activité disque sont déjà mesurés par chaque serveur MonitorFlow. Leurs déclencheurs deviennent des alertes aux mêmes niveaux, macros résolues par hôte.
- `net.tcp.service` et `net.tcp.port` deviennent des contrôles de port TCP ; `systemd.unit.*` et les `service.*` Windows des contrôles de service ; `log[]` et `logrt[]` des contrôles de journal.
- Les scénarios web, les éléments agent HTTP, `web.page.*` et `web.certificate.get` deviennent des contrôles de site web : l’URL de la première étape, les codes de réponse et le texte attendus, les redirections, les en-têtes et le nom d’utilisateur. Les déclencheurs sur `web.test.fail`, `web.test.rspcode` et sur ces éléments deviennent leur alerte, ceux sur `web.test.time` et sur l’expiration d’un certificat des seuils du contrôle. Les étapes suivantes, les variables, un POST et un texte attendu qui est une expression régulière sont signalés. Les mots de passe ne sont pas importés : saisissez-les ensuite dans le contrôle. `proc.num` devient un contrôle du service systemd de ce nom.
- Les déclencheurs de disponibilité de l’agent et `agent.ping` correspondent à l’alerte hors ligne de MonitorFlow, présente sur chaque serveur.
- Les éléments `icmpping` deviennent des contrôles de ping, `net.udp.service[ntp]` un contrôle que le serveur NTP répond, et `net.dns` un contrôle que le serveur DNS répond, exécutés depuis un relais du site ou le serveur central.
- Les éléments SNMP des MIB courantes (interfaces, ressources de l’hôte, onduleur, sondes de température, consommables d’imprimante) deviennent les contrôles SNMP de l’équipement, les autres OID un contrôle SNMP personnalisé. Les identifiants SNMP ne sont pas repris : saisissez-les sur la page de l’équipement. Les éléments `net.if.*` sont déjà mesurés sur chaque serveur.
- Un hôte lié au modèle « VMware » ou « VMware FQDN » devient un équipement vCenter, à l’adresse de `{$VMWARE.URL}` ; saisissez le mot de passe sur la page de l’équipement. Les hyperviseurs et invités que Zabbix a découverts par lui sont listés sur la page du vCenter, sans être ajoutés de nouveau.
- Un hôte lié à un modèle PostgreSQL, MySQL, MariaDB, Redis ou Docker de l’agent Zabbix ou de l’agent 2 reçoit le contrôle prêt à l’emploi de MonitorFlow de ce type, avec ses alertes par défaut, connecté là où le disent les macros du modèle ; les éléments et déclencheurs du modèle ne sont pas listés en plus. Les mots de passe ne sont pas importés : saisissez-les sur le contrôle. Les modèles ODBC ne peuvent pas être repris, sauf « MSSQL by ODBC », qui devient le contrôle SQL Server sur `{$MSSQL.PORT}`, comme « MSSQL by Zabbix agent 2 » sur `{$MSSQL.URI}`.
- Un hôte lié à un modèle JMX (« Generic Java JMX », « Apache Tomcat by JMX », « Apache Kafka by JMX ») reçoit à la place le contrôle Java de MonitorFlow, avec ses alertes par défaut. Il lit la JVM via l’agent Jolokia sur son port 8778, et non via la passerelle Java de Zabbix : ajoutez Jolokia à la JVM comme le montre [Comment surveiller une application Java](surveiller-java-jmx.md).
- Un hôte lié au modèle « Kubernetes cluster state by HTTP » ou « Kubernetes nodes by HTTP », ou à leurs modèles apparentés, reçoit un seul contrôle Kubernetes du cluster à l’adresse de `{$KUBE.API.URL}`, exécuté depuis le serveur central ou un relais. Le jeton est une macro secrète, jamais exportée : saisissez-le sur le contrôle avec la CA du cluster.
- Un hôte lié au modèle « Veeam Backup and Replication by HTTP » reçoit le contrôle Veeam Backup & Replication, à l’adresse et au port de `{$VEEAM.API.URL}` (l’hôte lui-même quand elle dit `localhost`) avec le compte de `{$VEEAM.USER}`, et ses alertes par défaut. Un hôte lié à « Veeam Backup Enterprise Manager by HTTP » reçoit le même contrôle, à l’adresse de `{$VEEAM.MANAGER.API.URL}` et sur le port 9419 du serveur de sauvegarde : ce modèle lisait les totaux d’Enterprise Manager, le contrôle lit chaque travail du serveur de sauvegarde. Le mot de passe est une macro secrète, jamais exportée : saisissez-le sur le contrôle, et, pour le modèle d’Enterprise Manager, le nom d’utilisateur d’un compte du rôle Veeam Backup Viewer, comme le montre [Comment surveiller Veeam Backup & Replication](surveiller-veeam-backup-replication.md).
- Les dépendances entre déclencheurs deviennent des dépendances entre les contrôles que ces déclencheurs sont devenus.
- Les périodes de maintenance ponctuelles deviennent des silences, les quotidiennes, hebdomadaires et mensuelles des fenêtres de maintenance, des hôtes et groupes d’hôtes qu’elles couvrent ; avec des tags, des contrôles issus des déclencheurs qui portent ces tags.
- Les règles de découverte réseau deviennent des analyses du réseau du site, avec leurs plages, leurs ports TCP, leurs identifiants SNMP et la fréquence la plus proche (chaque heure, jour ou semaine). Les actions de découverte ne sont pas reprises : MonitorFlow propose ce qu’une analyse trouve, et vous l’ajoutez.
- Les services et SLA (par l’API) deviennent des services métier, avec pour membres les contrôles que leurs tags désignent et l’objectif du SLA.
- `system.run`, les UserParameters, les éléments IPMI et les éléments JMX hors des modèles JMX ne peuvent pas être repris.

## Importer depuis Prometheus

**Par son API** : choisissez **Prometheus**, puis **API**, et saisissez l’**Adresse** de Prometheus (comme `http://prometheus.example.com:9090`) et, si vous voulez, l’**Adresse d’Alertmanager** et un **Jeton d’API** si Prometheus en demande un. Avec un Prometheus en marche, MonitorFlow voit les cibles résolues par la découverte par fichiers et les vrais noms d’hôte que donne node exporter. L’API d’Alertmanager masque les secrets : les destinataires webhook et de messagerie viennent donc plutôt des fichiers.

**Par des fichiers** : envoyez ensemble `prometheus.yml`, les fichiers de règles, les fichiers de découverte, `alertmanager.yml`, et le `blackbox.yml` du blackbox exporter et le `snmp.yml` de snmp_exporter si vous les utilisez.

Ce qui correspond à quoi :

- Les cibles node exporter deviennent des serveurs. Les sondes TCP d’un blackbox exporter deviennent des contrôles de port et ses sondes HTTP des contrôles de site web avec les codes de réponse, la méthode, les en-têtes, les redirections et les conditions sur le contenu du module (texte simple ; une vraie expression régulière est signalée), sur le serveur qui fait tourner l’exporter. Les sondes TCP avec `tls: true` deviennent des contrôles de site web du certificat. Les sondes ICMP deviennent des contrôles de ping et les sondes DNS un contrôle que le serveur DNS répond, de l’adresse sondée, qui devient un équipement quand aucun node exporter n’y tourne. Les cibles de snmp_exporter deviennent des équipements avec des contrôles SNMP, et les modules de `snmp.yml` des contrôles SNMP personnalisés. Les règles sur `probe_success` et `probe_http_status_code` deviennent leur alerte, celles sur `probe_duration_seconds` et `probe_ssl_earliest_cert_expiry - time()` des seuils du contrôle.
- Les règles node habituelles (cible en panne, processeur, charge, mémoire, espace disque, latence disque, unités systemd) deviennent des alertes avec leurs niveaux et leur durée `for:`, et `probe_success == 0` l’alerte de chaque sonde. Les fonctions sur une durée de ces mesures (`avg_over_time`, `min_over_time`, `max_over_time`, `delta`, `deriv`, `predict_linear`), les comparaisons avec `offset` et `absent` deviennent des alertes du même genre, approchées là où MonitorFlow les calcule autrement.
- Les autres exporters deviennent un contrôle que leur port répond, sur le serveur qui les fait tourner : MonitorFlow ne lit pas leurs métriques.
- Les cibles postgres_exporter (port 9187), mysqld_exporter (9104) et redis_exporter (9121) deviennent le contrôle PostgreSQL, MySQL ou Redis du serveur de l’exporter, au port par défaut de la base, un job nommé d’après SQL Server (`mssql`, `sqlserver`) le contrôle SQL Server de son serveur, et un job `cadvisor` le contrôle Docker de son serveur, chacun avec ses alertes par défaut. Les autres métriques de l’exporter ne sont pas reprises ; saisissez le mot de passe de la base sur le contrôle.
- Un job dont le nom contient `jmx` (l’exporter JMX) devient le contrôle Java de son serveur, qui lit Jolokia sur le port 8778 de la machine de l’exporter, avec ses alertes par défaut. Ajoutez Jolokia à la JVM ; les autres métriques de l’exporter ne sont pas reprises.
- Un job qui collecte un serveur d’API Kubernetes (`kubernetes-apiservers`, `apiserver`, ou des cibles sur le port 6443) devient le contrôle Kubernetes de cette adresse, avec ses alertes par défaut ; saisissez sur le contrôle le jeton et la CA du cluster.
- Toute autre expression est listée comme ne pouvant pas être reprise, avec l’expression.
- Les destinataires deviennent des canaux : e-mail, webhook, Slack, Microsoft Teams et Discord. Les routes d’Alertmanager ne sont pas reprises : dans MonitorFlow, un canal couvre tout ou un site.
- Les silences actifs deviennent des silences des serveurs que leurs filtres désignent, et les intervalles de mise en sourdine d’Alertmanager des fenêtres de maintenance.

## Prévisualiser, confirmer, annuler

1. Lisez les trois listes. Décochez ce que vous ne voulez pas : ce qui en dépend (les contrôles d’un serveur décoché) est laissé de côté aussi.
2. Choisissez **Créer** (le bouton dit combien d’éléments). Tout est créé en une fois et inscrit au journal d’audit.
3. Importer de nouveau la même configuration ne crée rien deux fois : les lignes que MonitorFlow a déjà affichent **Déjà là**.
4. Vous changez d’avis ? Ouvrez l’import sous **Imports précédents** et choisissez **Annuler cet import…**. Il supprime ce que l’import a créé, sauf les serveurs dont l’agent est déjà arrivé, qui gardent leurs contrôles.

Tout cela existe aussi dans l’API publique, sous `/api/v1/imports` : lister les sources, lire des fichiers ou se connecter, lire l’aperçu, confirmer avec les éléments à laisser de côté, et annuler.

## Installer les agents

Les serveurs importés affichent **En attente de l’agent** dans le parc et ne déclenchent pas d’alerte hors ligne. Sur la page d’un serveur, **Créer une commande d’installation** donne une commande prête à coller pour ce serveur. Vous pouvez aussi utiliser une commande d’installation du site depuis **Paramètres › Ajouter des serveurs** : un agent qui se connecte avec le même nom d’hôte, ou sa forme courte, reprend le serveur importé avec tous ses contrôles et alertes.

Les équipements importés n’ont pas besoin d’agent : leurs contrôles partent d’un relais du site ou du serveur central. Là où l’aperçu le dit, saisissez leurs identifiants SNMP, ou le mot de passe d’un vCenter, sur la page de l’équipement.

Laissez l’ancien outil tourner pendant que les agents arrivent. Les deux vous préviennent pendant ce temps ; arrêtez l’ancien quand chaque serveur remonte dans MonitorFlow.
