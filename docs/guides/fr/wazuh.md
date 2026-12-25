---
title: "Comment voir vos agents, vulnérabilités et alertes Wazuh dans MonitorFlow"
description: "Connectez Wazuh avec un compte en lecture seule : trouvez les serveurs sans agent Wazuh, soyez alerté quand un agent s’arrête ou qu’une alerte de sécurité grave arrive, et lisez les vulnérabilités de chaque serveur à côté de sa supervision."
slug: wazuh
lang: fr
translation: wazuh
---

# Comment voir vos agents, vulnérabilités et alertes Wazuh dans MonitorFlow

Wazuh liste les agents qu’il connaît. Il ne peut pas lister le serveur où personne n’en a installé. MonitorFlow connaît tous les serveurs : une fois connecté, il dit lesquels Wazuh ne protège pas, et montre sur la page de chaque serveur ce que Wazuh y voit. Il ne fait que lire : rien n’est installé ni changé dans Wazuh (ADR-0247).

## Ce que vous obtenez

- **La page Wazuh**, dans la barre latérale : chaque serveur et l’état de son agent Wazuh. « Déconnectés », « Sans agent » et « À confirmer » viennent d’abord.
- **Un onglet Wazuh** sur chaque serveur : son agent, ses alertes graves des 7 derniers jours et ses vulnérabilités, les pires d’abord. Cinquante de chaque au plus ; le reste est dans Wazuh.
- **Trois alertes**, actives dès le départ, que vous changez ou désactivez par site ou par serveur comme les autres :

| Alerte | Gravité | Quand |
| --- | --- | --- |
| Agent Wazuh | Avertissement | Déconnecté depuis 30 minutes alors que MonitorFlow reçoit toujours le serveur |
| Alertes Wazuh élevées | Avertissement | Au moins une dans la dernière heure : niveau 12 à 14 dans Wazuh 4, `high` dans Wazuh 5 |
| Alertes Wazuh critiques | Critique | Au moins une dans la dernière heure : niveau 15 ou plus dans Wazuh 4, `critical` dans Wazuh 5 |

Mille alertes sur un serveur ouvrent un incident par gravité, pas mille. Il se résout après une heure sans nouvelle alerte. Les vulnérabilités n’en ouvrent aucun, car elles restent des semaines : ajoutez un seuil sur `monitorflow_wazuh_vulnerabilities` si vous en voulez un.

Quand la plupart des agents sont perdus en même temps, la cause est Wazuh ou son réseau : une seule notification le dit, et les serveurs n’alertent pas un par un. Il en va de même quand Wazuh ne répond plus depuis 15 minutes.

## Avant de commencer

- Wazuh 4.8 ou plus récent, 5 compris.
- Le serveur central doit joindre le serveur Wazuh sur le port 55000 et l’indexeur de Wazuh sur le port 9200, en TCP. L’indexeur est facultatif : sans lui, vous avez l’état des agents, pas les vulnérabilités ni les alertes.
- Vous êtes administrateur global dans MonitorFlow.

## 1. Créer un compte en lecture seule dans Wazuh

Il y en a deux, car le serveur Wazuh et son indexeur gardent chacun leurs utilisateurs. Choisissez un mot de passe d’au moins 12 caractères, avec des majuscules, des minuscules, un chiffre et un symbole.

**Sur le serveur Wazuh**, avec `jq` installé. La première commande demande le mot de passe d’un administrateur de l’API du serveur, ici `wazuh` :

```sh
API=https://localhost:55000
TOKEN=$(curl -k -u wazuh -X POST "$API/security/user/authenticate?raw=true")
wz() { curl -sk -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' -X "$1" "$API$2" ${3:+-d "$3"}; }

wz POST /security/users '{"username": "monitorflow", "password": "a-long-Passw0rd"}'
wz POST /security/roles '{"name": "monitorflow"}'
USER_ID=$(wz GET '/security/users?limit=1000' | jq '.data.affected_items[] | select(.username == "monitorflow").id')
ROLE_ID=$(wz GET '/security/roles?limit=1000' | jq '.data.affected_items[] | select(.name == "monitorflow").id')
POLICY_ID=$(wz GET '/security/policies?limit=1000' | jq '.data.affected_items[] | select(.name == "agents_read_agents").id')
wz POST "/security/roles/$ROLE_ID/policies?policy_ids=$POLICY_ID"
wz POST "/security/users/$USER_ID/roles?role_ids=$ROLE_ID"
```

`agents_read_agents` est une politique fournie par Wazuh. Elle permet au compte de lire la liste des agents, et rien d’autre.

**Sur l’indexeur de Wazuh**, avec le mot de passe de son utilisateur `admin` :

```sh
INDEXER=https://localhost:9200
curl -k -u admin -H 'Content-Type: application/json' -X PUT "$INDEXER/_plugins/_security/api/roles/monitorflow" -d '{
  "index_permissions": [{
    "index_patterns": ["wazuh-alerts-*", "wazuh-findings-v5-*", "wazuh-states-vulnerabilities*"],
    "allowed_actions": ["read"]
  }]
}'
curl -k -u admin -H 'Content-Type: application/json' -X PUT "$INDEXER/_plugins/_security/api/internalusers/monitorflow" -d '{
  "password": "a-long-Passw0rd",
  "opendistro_security_roles": ["monitorflow"]
}'
```

Les trois noms d’index sont ceux de Wazuh 4 et 5 ; ceux que vous n’avez pas ne gênent pas. Si vous appliquez plus tard les fichiers de sécurité de Wazuh avec `securityadmin.sh`, relancez ensuite ces deux commandes, car il les remplace.

## 2. Noter les certificats

Wazuh crée ses propres certificats à l’installation, que le serveur central ne connaît pas. Affichez leurs empreintes sur le serveur Wazuh, pour les comparer à l’étape suivante. Si l’indexeur est sur une autre machine, lancez la commande là-bas pour le port 9200 :

```sh
for port in 55000 9200; do
  openssl s_client -connect localhost:$port </dev/null 2>/dev/null | openssl x509 -noout -subject -fingerprint -sha256
done
```

## 3. Connecter

1. Ouvrez **Paramètres › Intégrations › Wazuh**.
2. Saisissez l’adresse, l’utilisateur et le mot de passe de l’API du serveur, puis ceux de l’indexeur. Pour vous passer de l’indexeur, désactivez **Lire aussi les vulnérabilités et les alertes**.
3. Cliquez sur **Tester et enregistrer**. Quand un certificat n’est pas connu, son empreinte s’affiche : comparez-la à celle que vous avez notée, puis cliquez sur **Faire confiance à ce certificat**. Aucun mot de passe n’est envoyé avant.
4. Quand les deux répondent, la connexion est enregistrée. Cliquez sur **Voir les serveurs**.

Sous **Avancé**, l’adresse du tableau de bord Wazuh ajoute un bouton **Ouvrir Wazuh** aux pages.

## 4. Vérifier les correspondances

Un agent est relié au serveur de même nom, avec ou sans son domaine. Si vous gérez plusieurs clients, son adresse doit aussi être l’une de celles du serveur, car deux clients peuvent avoir chacun un `web-01` : sinon il est **À confirmer** et rien de lui ne s’affiche avant que vous le fassiez. Le menu **⋯** d’un serveur permet de confirmer, de choisir un autre agent, ou de dire qu’aucun agent n’y est attendu.

## Quand cela ne marche pas

| Ce que vous voyez | Que faire |
| --- | --- |
| Pas de réponse | Vérifiez l’adresse et le port depuis le serveur central : `curl -k https://wazuh.example.com:55000` doit répondre quelque chose, même une erreur |
| Le certificat n’est pas de confiance, alors qu’il l’était | Il a été renouvelé. Comparez la nouvelle empreinte comme à l’étape 2, puis faites-lui confiance |
| L’utilisateur ou le mot de passe est refusé | Les deux comptes sont distincts : regardez lequel échoue. Après 50 refus, Wazuh bloque l’adresse pendant 5 minutes |
| Le compte ne voit aucun agent | La politique manque au rôle, ou le rôle à l’utilisateur : relancez les deux dernières commandes du premier bloc |
| Le compte n’a pas le droit de lire ceci | Les noms d’index ci-dessus manquent au rôle de l’indexeur |
| Les vulnérabilités disent « Inconnu » | Wazuh n’en signale sur aucun serveur. Vérifiez que `<vulnerability-detection>` est activé dans Wazuh, et attendez sa première analyse |
| Un serveur dit « Aucun agent » mais en a un | Les noms diffèrent : choisissez son agent dans le menu **⋯** |

## Avec l’API publique

Tout ceci est sous `/api/v1/wazuh` et `/api/v1/servers/{id}/wazuh`, étiquette `wazuh` de la documentation de l’API. Par exemple, les serveurs sans agent :

```sh
curl -s -H "Authorization: Bearer $MF_API_KEY" https://monitorflow.example.com/api/v1/wazuh/servers \
  | jq -r '.servers[] | select(.state == "missing") | .hostname'
```
