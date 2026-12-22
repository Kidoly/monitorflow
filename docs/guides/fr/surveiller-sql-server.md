---
title: "Comment surveiller SQL Server"
description: "Suivez les connexions, lots de requêtes, la durée de vie des pages, les blocages, la taille des bases et des journaux et les réplicas Always On de SQL Server, et soyez alerté quand il ne répond plus, avec le contrôle prêt à l’emploi de MonitorFlow."
slug: surveiller-sql-server
lang: fr
translation: monitor-sql-server
---

# Comment surveiller SQL Server

Un ERP, un logiciel de comptabilité ou une application métier dépend souvent d’une seule instance SQL Server sur un seul serveur Windows. Quand elle s’arrête ou ralentit, tous ses utilisateurs sont bloqués. MonitorFlow se connecte avec un identifiant qui ne peut que lire l’état du serveur, et vous prévient en une à deux minutes quand SQL Server ne répond plus ou commence à peiner.

## Pourquoi c’est important

SQL Server s’arrête après une mise à jour Windows qui a redémarré le serveur en laissant le service arrêté, quand un lecteur de données ou de journaux se remplit, quand le mot de passe du compte de service a changé, ou après un plantage. Les utilisateurs appellent : l’application « ne s’ouvre pas », et l’on cherche longtemps quel serveur est en cause.

Les ennuis commencent souvent plus tôt : une session garde un verrou et les autres attendent derrière elle, le pool de mémoires tampons (buffer pool) est trop petit et les pages quittent la mémoire en quelques secondes, un journal de transactions ne peut plus grandir faute de place, un secondaire Always On prend du retard. Les compteurs de SQL Server le montrent en premier.

## Ce que MonitorFlow vérifie

### Le contrôle SQL Server

L’entrée « SQL Server » du catalogue (un « Contrôle d’application ») fonctionne avec SQL Server 2012 ou plus récent, sous Windows ou Linux. Chaque minute, il se connecte et lit :

- s’il répond et si la connexion réussit, et en combien de temps ;
- les connexions utilisateur par rapport au réglage `user connections` (32 767 quand il n’y a pas de limite) ;
- les lots de requêtes par seconde, la durée de vie des pages (page life expectancy) et le taux de succès du cache ;
- les requêtes bloquées par le verrou d’une autre, la plus longue attente parmi elles, et la requête la plus longue en cours ;
- les attentes de verrous par seconde et les interblocages ;
- la taille des fichiers de données et du journal de transactions de chaque base, et le remplissage de chaque journal ;
- avec Always On, la connexion et la santé de chaque réplica, et pour chaque base d’un secondaire, le journal pas encore envoyé, le journal pas encore rejoué et son retard (SQL Server 2016 ou plus récent).

Les métriques portent le nom du contrôle : `monitorflow_mssql_up`, `monitorflow_mssql_page_life_expectancy_seconds`, etc. (avec un autre nom de contrôle, ce nom remplace `mssql`). Une base est l’instance de ses métriques (`shop`), un réplica `groupe/serveur` et une base sur un réplica `groupe/serveur/base`.

Avec « Ajouter les alertes recommandées » activé, ces alertes l’accompagnent :

| Métrique | Avertissement | Critique | Pendant |
| --- | --- | --- | --- |
| `monitorflow_mssql_up` (il répond et la connexion réussit) | Aucun | Sous 1 | 2 minutes |
| `monitorflow_mssql_connections_ratio` | Au-delà de 0,8 (80 %) | Au-delà de 0,95 | 5 minutes |
| `monitorflow_mssql_page_life_expectancy_seconds` | Sous 300 | Aucun | 15 minutes |
| `monitorflow_mssql_buffer_cache_hit_ratio` | Sous 0,95 | Aucun | 30 minutes |
| `monitorflow_mssql_processes_blocked` | Au-delà de 0 | Aucun | 5 minutes |
| `monitorflow_mssql_deadlocks` (depuis le dernier contrôle) | Au-delà de 0 | Aucun | Tout de suite |
| `monitorflow_mssql_log_used_ratio` (par base) | Au-delà de 0,8 | Au-delà de 0,95 | 5 minutes |
| `monitorflow_mssql_ag_replica_connected` (par réplica) | Aucun | Sous 1 | 2 minutes |
| `monitorflow_mssql_ag_replica_healthy` (par réplica) | Aucun | Sous 1 | 5 minutes |
| `monitorflow_mssql_ag_log_send_queue_bytes` (par base d’un secondaire) | Au-delà de 1 Gio | Aucun | 10 minutes |
| `monitorflow_mssql_ag_secondary_lag_seconds` (par base d’un secondaire) | Au-delà de 300 (5 minutes) | Au-delà de 1800 (30 minutes) | 5 minutes |

Les alertes Always On restent muettes sur un serveur sans groupe de disponibilité : les métriques n’existent pas. Une durée de vie des pages de 300 secondes est le plancher habituel d’un petit serveur ; sur un serveur doté de beaucoup de mémoire, relevez-le (une règle courante : 300 par tranche de 4 Go de pool de mémoires tampons).

### Contrôles de service et de port

Deux contrôles plus simples gardent leur place, par exemple sur un serveur où vous ne voulez pas d’identifiant SQL Server :

| Entrée du catalogue | Ce qu’elle vérifie | Alerte par défaut |
| --- | --- | --- |
| « SQL Server actif » | Le service Windows `MSSQLSERVER`, l’instance par défaut, est démarré. Métrique `service_mssqlserver_active` : 1 démarré, 0 sinon | Critique s’il s’arrête, pendant 1 minute |
| « SQL Server répond » | Le port 1433 accepte une connexion TCP sur 127.0.0.1. Métrique `port_1433_up` | Critique en cas d’échec, pendant 1 minute |

**Les instances nommées** tournent sous `MSSQL$` suivi du nom de l’instance, par exemple `MSSQL$SQLEXPRESS` : saisissez le nom du service, pas son nom d’affichage. Un service absent compte comme arrêté : un mauvais nom déclenche une alerte. Pour surveiller aussi l’Agent SQL Server, ajoutez « Un service Windows tourne » avec `SQLSERVERAGENT` (ou `SQLAgent$` suivi du nom de l’instance). Sous Linux, utilisez « Un service tourne » avec `mssql-server`.

SQL Server écrit ses erreurs dans le journal d’événements Application : « Erreurs du journal d’événements Application » lève un avertissement à chaque nouvel événement d’erreur ou critique. L’espace disque de chaque lecteur est vérifié sans configuration.

## Créer un identifiant qui ne lit que l’état du serveur

Le contrôle se connecte avec un identifiant SQL Server, ou avec un compte Windows (plus bas). Dans les deux cas, il faut un seul droit : `VIEW SERVER STATE`, ou `VIEW SERVER PERFORMANCE STATE` à partir de SQL Server 2022. Il permet de lire les compteurs et les sessions du serveur, pas vos données, et n’a besoin d’aucun utilisateur dans aucune base. Dans SQL Server Management Studio, ou avec `sqlcmd`, en administrateur :

```sql
CREATE LOGIN monitorflow WITH PASSWORD = 'choisissez-un-long-mot-de-passe';
GRANT VIEW SERVER STATE TO monitorflow;
-- SQL Server 2022 et plus récent : le droit plus restreint suffit.
-- GRANT VIEW SERVER PERFORMANCE STATE TO monitorflow;
```

Sur un groupe de disponibilité, créez l’identifiant sur chaque réplica : les identifiants ne sont pas copiés avec les bases.

**Un identifiant SQL Server demande que l’authentification SQL Server soit activée.** Beaucoup de serveurs n’acceptent que les connexions Windows. Dans Management Studio, ouvrez « Propriétés › Sécurité » du serveur, choisissez « Mode d'authentification SQL Server et Windows », puis redémarrez le service. Ou connectez-vous plutôt avec un compte Windows.

### Ou se connecter avec un compte Windows

Sur un serveur Windows, l’agent peut se connecter avec un compte Windows, par Windows lui-même (Kerberos dans un domaine, NTLM sinon) : pas d’identifiant SQL Server, pas de mot de passe à garder. L’agent tourne sous `NT SERVICE\MonitorFlowAgent`, le compte que SQL Server voit quand il tourne sur la même machine. Donnez-lui le droit :

```sql
CREATE LOGIN [NT SERVICE\MonitorFlowAgent] FROM WINDOWS;
GRANT VIEW SERVER STATE TO [NT SERVICE\MonitorFlowAgent];
```

Quand l’agent vérifie un SQL Server sur une autre machine du domaine, SQL Server voit le compte d’ordinateur de l’agent, son nom suivi de `$` : `CREATE LOGIN [EXAMPLE\APP1$] FROM WINDOWS;`, puis le même `GRANT`. Pour un autre compte, un compte de service du domaine par exemple, saisissez-le sous la forme `EXAMPLE\svc-monitor` (ou `svc-monitor@example.com`) dans « Nom d’utilisateur » avec son mot de passe, gardé scellé comme celui d’un identifiant SQL Server.

Kerberos demande le nom complet du serveur dans « Adresse » (`db1.example.com`) et le nom de principal de service de SQL Server, `MSSQLSvc/db1.example.com:1433`, enregistré dans le domaine, ce que SQL Server fait lui-même quand son compte de service en a le droit. Avec `127.0.0.1` ou une adresse, Windows se connecte en NTLM, ce qui marche pour un SQL Server sur la même machine et dans la plupart des domaines.

La connexion Windows ne tourne que sur l’agent d’un serveur Windows : le serveur central et les relais tournent sous Linux et ne peuvent pas se connecter à Windows. Le formulaire ne la propose donc que sur les serveurs Windows, et l’API la refuse quand « Vérifié depuis » désigne le serveur central ou un relais.

**TCP doit être activé.** SQL Server Express est livré avec TCP/IP désactivé : dans le Gestionnaire de configuration SQL Server, activez TCP/IP pour l’instance, puis redémarrez-la.

**Une instance nommée** (`SQLEXPRESS`, `SALES`) choisit en général son port au démarrage. Saisissez son nom dans « Instance nommée » et laissez « Port » vide : à chaque contrôle, MonitorFlow demande à SQL Server Browser (le service `SQLBrowser`, port UDP 1434) le port de l’instance, et la suit donc quand son port change. SQL Server Browser doit tourner, et le pare-feu Windows accepter UDP 1434 depuis la machine qui fait le contrôle. Si vous avez donné un port fixe à l’instance, saisissez-le aussi dans « Port » : Browser n’est alors pas interrogé. Avec des cibles de ports sur l’agent, le port 1434 et celui de l’instance doivent tous deux en faire partie.

## Mise en place

Sous Linux, l’agent a peut-être déjà vu SQL Server : en haut de l’onglet « Capteurs » du serveur, « Contrôles recommandés » indique alors « SQL Server is running », avec les instructions ci-dessus. « Ajouter 2 contrôles… » (« Ajouter le contrôle… » quand seul le port a été vu) ouvre ce qu’il propose, déjà rempli : le contrôle de son service et ce contrôle sur `127.0.0.1`, port 1433, en tant que `monitorflow`, chacun avec ses alertes. Saisissez le mot de passe de la connexion dans « Mot de passe », puis cliquez sur « Ajouter 2 contrôles » : rien n’est ajouté tant que le mot de passe manque.

Sous Windows, l’agent a peut-être déjà vu SQL Server : en haut de l’onglet « Capteurs » du serveur, « Contrôles recommandés » indique alors « SQL Server is running » pour l’instance par défaut, et ajoute en un clic le contrôle de son service, un contrôle du port 1433 quand il écoute, et le contrôle SQL Server connecté avec le compte de l’agent (« Un compte Windows », sans nom d’utilisateur), chacun avec ses alertes. Créez d’abord la connexion de ce compte, comme le montre [Ou se connecter avec un compte Windows](#ou-se-connecter-avec-un-compte-windows) ; la recommandation le rappelle aussi. Une instance nommée apparaît comme « A named SQL Server instance is running », avec le seul contrôle de son service : ajoutez son contrôle SQL Server comme ci-dessous, avec son nom dans « Instance nommée ». Sinon :

1. Ouvrez « Parc », cliquez sur la machine SQL Server et restez sur l’onglet « Capteurs ».
2. Cliquez sur « Ajouter un contrôle » et tapez `SQL Server` dans « Trouver un contrôle ».
3. Choisissez « SQL Server », le « Contrôle d’application ».
4. Gardez `127.0.0.1` dans « Adresse » et laissez « Port » vide si SQL Server tourne sur ce serveur à son port par défaut, 1433. Pour une instance nommée, saisissez son nom dans « Instance nommée ».
5. Dans « Se connecter avec », gardez « Une connexion SQL Server » : laissez « Nom d’utilisateur » vide pour `monitorflow` ou saisissez l’identifiant, et son mot de passe dans « Mot de passe ». Ou choisissez « Un compte Windows » et laissez « Nom d’utilisateur » et « Mot de passe » vides pour vous connecter avec le compte de l’agent.
6. Laissez « Ajouter les alertes recommandées » activé, puis cliquez sur « Ajouter le contrôle ».

Le mot de passe est gardé scellé sur le serveur central, chiffré comme ses autres secrets. Il n’est jamais réaffiché, jamais écrit dans un journal, et l’API indique seulement s’il est défini. Le formulaire ne modifie pas un contrôle une fois ajouté : pour le diriger vers une autre adresse, supprimez-le et ajoutez-le de nouveau. Par l’API, une mise à jour qui change `host` ou `port` doit contenir de nouveau le mot de passe : un mot de passe gardé ne part jamais vers une nouvelle adresse.

Dans « Plus d’options », « Chiffrement » vaut « Quand le serveur le propose » (par défaut : la session est chiffrée avec le certificat de SQL Server, même celui qu’il crée lui-même au démarrage, qui n’est pas vérifié), « Obligatoire, certificat vérifié » (le certificat doit être signé par une autorité de confiance de la machine, pour le nom saisi dans « Adresse »), « Strict (TDS 8.0), certificat vérifié » ou « Aucun ». Le chiffrement strict, à partir de SQL Server 2022, démarre TLS avant tout échange, comme un site web, et vérifie le certificat comme « Obligatoire, certificat vérifié » ; choisissez-le quand SQL Server a activé « Force Strict Encryption », qui refuse tout autre client. Avec « Aucun », le mot de passe traverse le réseau en clair : réservez-le à un contrôle sur le serveur lui-même, et seulement si SQL Server refuse le chiffrement. Quand le chiffrement est demandé et que SQL Server ne le propose pas, le contrôle échoue plutôt que d’envoyer le mot de passe en clair.

Le contrôle tourne toutes les 60 secondes par défaut. Pour surveiller d’un coup tous les serveurs SQL Server d’un site, choisissez « Chaque serveur de » suivi du site sous « Ajouter à », si tous les serveurs du site font tourner SQL Server avec le même identifiant.

### Où tourne le contrôle

« Vérifié depuis » choisit qui se connecte :

- « L’agent de ce serveur » (par défaut) : l’agent de la machine SQL Server, Windows ou Linux, se connecte à `127.0.0.1`. Lui seul peut se connecter avec un compte Windows. Si son administrateur a défini des cibles de ports (`sensors.port_targets` dans `agent.toml`), l’adresse et le port doivent en faire partie.
- « Le serveur central », ou « Relais » suivi du nom d’un relais du site : pour le vérifier de l’extérieur, comme les applications l’atteignent. Saisissez l’adresse du serveur dans « Adresse », et autorisez le port dans le pare-feu Windows depuis le serveur central ou le relais. Le serveur central ne se connecte jamais aux adresses link-local (`169.254.x.x`, `fe80::`).

Un équipement, une machine sans agent comme une Azure SQL Managed Instance, propose le même contrôle sous « Ajouter un contrôle » sur sa page : il tourne toujours depuis le serveur central ou un relais, vers l’adresse de l’équipement.

### Par l’API

L’API publique ajoute le même contrôle : `POST /api/v1/servers/{id}/sensor_configs` avec le type, ses paramètres, et `default_alerts` pour ajouter les alertes recommandées. `GET /api/v1/check-templates` liste les métriques et alertes de chaque type.

```json
{
  "kind": "mssql",
  "interval_ms": 60000,
  "params": { "host": "127.0.0.1", "port": "1433", "user": "monitorflow", "password": "choisissez-un-long-mot-de-passe" },
  "default_alerts": true
}
```

Une instance nommée, avec le compte Windows de l’agent et le chiffrement strict :

```json
{
  "kind": "mssql",
  "interval_ms": 60000,
  "params": { "host": "db1.example.com", "instance": "SALES", "auth": "windows", "tls": "strict" },
  "default_alerts": true
}
```

`instance` désigne l’instance (son port vient alors de SQL Server Browser, sauf si `port` est donné), `auth` vaut `sql` (par défaut) ou `windows`, et `tls` vaut `prefer`, `verify`, `strict` ou `off`.

### Contrôles de service et de port

1. Dans « Trouver un contrôle », tapez `SQL Server` et choisissez « SQL Server actif ». Gardez `MSSQLSERVER` dans « Service » ou saisissez votre instance nommée.
2. Laissez « Lever une alerte critique en cas d’échec » activé. Sous « Ajouter à », choisissez « Ce serveur seulement » ou « Chaque serveur de » suivi du site, puis cliquez sur « Ajouter le contrôle ».
3. Faites de même avec « SQL Server répond », avec votre port s’il diffère de 1433.

Ne les ajoutez à tout un site que si tous ses serveurs font tourner SQL Server : sur les autres, le service absent déclenche une alerte.

## Modifier l’alerte

Les alertes recommandées sont des alertes ordinaires, une par métrique. Dans l’onglet « Capteurs » du serveur, le contrôle tient sur une ligne : quand l’une de ses alertes s’ouvre, la ligne affiche cette métrique, et « Modifier » dans son menu ouvre cette alerte, comme le fait « Voir le capteur » sur la page de l’alerte. « Avertissement à » et « Critique à » règlent les seuils (vides pour aucun), « Pendant au moins » le nombre de minutes que le problème doit durer (0 : tout de suite ; plus long évite une alerte quand Windows Update redémarre le serveur), et « Appliquer à » ce serveur ou tous ceux du site. « Désactiver cette alerte… » arrête cette alerte seule. Un serveur qui fait tourner des traitements de nuit peut bloquer quelques minutes exprès : allongez « Pendant au moins » de `processes_blocked` plutôt que de la désactiver.

Un contrôle ajouté à chaque serveur d’un site liste toutes ses alertes sous « Quand alerter » sur la page « Alertes et contrôles » du site, chacune avec « Modifier ». Par l’API, `GET /api/v1/servers/{id}/thresholds` liste les alertes d’un serveur et `PUT /api/v1/thresholds/{id}` en modifie une.

Les contrôles de service et de port se règlent depuis leur propre ligne : ouvrez son menu et choisissez « Modifier », où « Alerte » règle critique ou avertissement. Sur la page « Alertes et contrôles » d’un site, les mêmes réglages sont sous « Quand alerter », avec « Lever » pour la gravité.

## Où part l’alerte

Les alertes s’affichent aussitôt dans « Supervision › Incidents ». Pour être prévenu, ajoutez un canal dans « Paramètres › Notifications » : e-mail, webhook, Slack, Teams ou Discord, pour tout, un client ou un site. Une alerte critique que personne n’acquitte en 15 minutes part aussi aux administrateurs les plus proches qui ont indiqué comment les joindre sur la page « Astreinte ».

## Quand l’alerte se déclenche

Le message indique le contrôle, sa valeur, et le serveur avec son site :

```
Critical: mssql_up is 0 on sql-1 (paris)
Warning: mssql_processes_blocked is 3 on sql-1 (paris)
Critical: mssql_log_used_ratio shop is 0.97 on sql-1 (paris)
Critical: service_mssqlserver_active MSSQLSERVER is 0 on sql-1 (paris)
```

Un e-mail reprend cette ligne en objet, après `[MonitorFlow]`, avec un lien vers l’alerte. Un message commençant par `Resolved:` suit quand SQL Server revient.

Quand `mssql_up` vaut 0, son étiquette `reason` dit pourquoi, et son étiquette `error` donne les mots de SQL Server :

| `reason` | Que vérifier |
| --- | --- |
| `connect` | Rien ne répond à cette adresse et ce port : SQL Server est arrêté, TCP/IP est désactivé, l’instance écoute sur un autre port, ou un pare-feu refuse la connexion. Avec une instance nommée : SQL Server Browser n’a pas répondu sur UDP 1434, ne connaît pas l’instance, ou a donné un port hors des cibles de ports de l’agent |
| `timeout` | Pas de réponse à temps : un pare-feu qui jette les paquets, ou un serveur trop chargé pour répondre |
| `tls` | Le chiffrement a échoué : SQL Server n’en propose pas alors que le contrôle le demande, ou l’exige alors que « Chiffrement » vaut « Aucun », ou, avec « Obligatoire, certificat vérifié » ou en strict, son certificat n’est pas de confiance ou ne correspond pas au nom saisi dans « Adresse ». Le strict demande SQL Server 2022 ou plus récent, avec un certificat configuré |
| `login` | Mauvais identifiant ou mot de passe (erreur 18456), authentification SQL Server désactivée, ou mot de passe de l’identifiant expiré. Avec un compte Windows : pas d’identifiant pour lui dans SQL Server (erreur 18456), ou Windows a refusé la connexion (l’étiquette `error` donne son code) |
| `permission` | Il manque `VIEW SERVER STATE` à l’identifiant (erreur 300) |
| `protocol` | Autre chose a répondu sur ce port, ou SQL Server a répondu d’une façon que le contrôle ne lit pas |

Cliquez sur « Prendre en charge » sur la page de l’alerte, puis vérifiez :

1. **Le service :** `Get-Service MSSQLSERVER` dans PowerShell, puis `Start-Service MSSQLSERVER` s’il suffit de le démarrer.
2. **La cause de l’arrêt :** les journaux Application et Système dans l’Observateur d’événements, et le `ERRORLOG` de SQL Server dans le dossier `Log` de l’instance.
3. **L’espace disque :** un lecteur de données ou de journaux plein arrête les bases. L’onglet « Capteurs » affiche chaque lecteur.
4. **Les blocages :** `SELECT session_id, blocking_session_id, wait_time, wait_type FROM sys.dm_exec_requests WHERE blocking_session_id <> 0;` montre qui attend et qui bloque.
5. **Un journal qui se remplit :** `SELECT name, log_reuse_wait_desc FROM sys.databases;` dit ce qui empêche de réutiliser le journal : une sauvegarde du journal qui ne tourne pas, une transaction longue, ou un réplica en retard.

## Pas encore de MonitorFlow ?

MonitorFlow est libre et gratuit. Installez le serveur central sur une machine Linux en une ligne :

```sh
curl -fsSL https://github.com/Kidoly/monitorflow/releases/latest/download/install-server.sh | sudo sh
```

Ouvrez ensuite « Paramètres › Ajouter des serveurs » dans l’interface web, choisissez Windows, et lancez la ligne affichée dans PowerShell en tant qu’administrateur sur chaque serveur. Voir [Installer le serveur](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-server.md) et [Installer l’agent](https://github.com/Kidoly/monitorflow/blob/main/docs/deploy-agent.md#windows) (en anglais).
