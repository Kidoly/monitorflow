---
title: "Comment voir quels contrôles manquent à un serveur"
description: "Laissez l’agent MonitorFlow trouver les logiciels de chaque serveur, voyez sur la page du serveur les contrôles qu’il leur faut, et choisissez à quelle fréquence les agents regardent."
slug: controles-recommandes
lang: fr
translation: recommended-checks
---

# Comment voir quels contrôles manquent à un serveur

Les serveurs changent : quelqu’un installe Redis, monte un partage de sauvegarde, lance nginx sur un nouveau port. Personne n’ajoute les contrôles, et la première alerte vient des utilisateurs. L’agent MonitorFlow regarde ce qui tourne sur son serveur, et la page du serveur propose les contrôles qui le surveilleraient. Rien n’est ajouté tant que personne ne clique.

## Ce que regarde l’agent

Sous Linux, l’agent liste les services systemd actifs, les ports TCP en écoute et les systèmes de fichiers montés qui portent des données, partages réseau compris. Il envoie ce qu’il a vu au serveur central à son premier regard, quelques secondes après son démarrage, puis dès que cela change, et de nouveau toutes les heures même si rien n’a changé (à chaque regard quand l’intervalle du site est plus long). Un regard lance un seul `systemctl`, lit trois fichiers de `/proc` et regarde si quelques sockets nommés par les règles de découverte existent, comme celui de Docker : son coût ne se remarque pas.

Sous Windows, l’agent liste les services Windows actifs, les ports TCP en écoute, et les lecteurs fixes et réseau qu’il peut voir, et les envoie aux mêmes moments. Un regard lance un seul script PowerShell intégré à l’agent, en lecture seule, un peu plus coûteux qu’un regard sous Linux. Les recommandations couvrent IIS, SQL Server, Hyper-V, Active Directory et DNS. Sous Windows, un agent qui n’est pas à jour n’indique rien tant qu’il n’est pas mis à jour.

Le serveur central en tire des recommandations : « PostgreSQL is running » propose un contrôle de son service et du port 5432, un partage monté depuis `nas.example.com` propose de vérifier que le serveur de fichiers répond. Un logiciel qui a déjà ses contrôles n’est pas proposé.

## Voir les recommandations

1. Ouvrez « Parc » et cliquez sur le serveur.
2. Sur son onglet « Capteurs », « Contrôles recommandés » liste chaque recommandation avec ce que l’agent a vu et les contrôles qu’elle ajoute.
3. « Ajouter 2 contrôles » (ou « Ajouter le contrôle ») ajoute ces contrôles avec leurs alertes, comme un ajout à la main. « Modifier… » les montre d’abord dans les champs de « Ajouter un contrôle », pour changer un service, une adresse, la fréquence ou une alerte. « Écarter » masque une recommandation pour ce serveur ; « Afficher les écartés » la montre de nouveau avec « Rétablir ».

Un contrôle qui a besoin de ce que vous seul avez, comme le mot de passe d’une base de données ou un jeton Proxmox VE, ne s’ajoute pas en un clic : son bouton indique « Ajouter le contrôle… » et ouvre ces champs, et rien n’est ajouté avant qu’ils soient remplis. Une recommandation peut aussi dire ce qu’il faut faire à la main, comme créer ce jeton ou permettre à l’agent d’utiliser le socket de Docker.

Les contrôles d’un même logiciel échouent souvent ensemble : quand nginx s’arrête, son port et son site aussi. Quand ce que voit l’agent ne laisse aucun doute, MonitorFlow les relie : un seul incident s’ouvre pour une même cause et nomme les autres. Cela vaut aussi pour les contrôles que vous aviez déjà, dans l’heure. Les liens sont dans l’onglet « Dépend de » du serveur, où vous pouvez les retirer ; un lien retiré ne revient pas.

Les lecteurs voient les recommandations ; les opérateurs et les administrateurs du site les ajoutent et les écartent.

Vous venez d’installer quelque chose ? « Analyser maintenant », en haut du cadre, demande à l’agent de regarder tout de suite au lieu d’attendre l’intervalle du site. Le bouton indique « Analyse en cours… » jusqu’à la réponse de l’agent, en général en quelques secondes, puis le cadre montre ce qu’il a trouvé. La demande est inscrite au journal d’audit sous `discovery.scan`. Pour un agent qui n’est pas à jour, le cadre demande de le mettre à jour, et pour un serveur dont l’agent n’est pas connecté, il le dit.

## Choisir à quelle fréquence les agents regardent

Les agents regardent toutes les 5 minutes, sauf si leur site dit autre chose.

1. Ouvrez « Paramètres › Sites » et cliquez sur « Alertes et contrôles » sous le site.
2. Sous « Contrôles recommandés », choisissez la fréquence : de toutes les minutes à toutes les 24 heures.

Les agents connectés suivent le nouvel intervalle en quelques secondes, compté depuis leur dernier regard. Regardez plus souvent sur un site où les logiciels vont et viennent, moins souvent sur mille serveurs tranquilles. Les agents qui ne sont pas à jour continuent de regarder toutes les 5 minutes : mettez-les à jour pour qu’ils suivent l’intervalle du site.

Les opérateurs et les administrateurs du site le modifient ; le changement est inscrit au journal d’audit sous `site.discovery_interval`.

## Demander d’autres contrôles à l’IA

Les recommandations viennent de règles qui connaissent les logiciels courants. Quand l’IA est configurée, on peut aussi lui demander, serveur par serveur, les contrôles que ces règles ne proposent pas. C’est facultatif, désactivé par défaut même quand l’IA est active, et cela ne coûte rien tant que personne ne demande.

1. Un administrateur global ouvre « Paramètres › IA » et active « Suggestions de contrôles ».
2. Sur l’onglet « Capteurs » d’un serveur, sous les contrôles recommandés, « Contrôles suggérés par l’IA » propose le bouton « Demander à l’IA ». Chaque clic est une requête payante auprès de votre fournisseur d’IA, faite à ce moment-là et jamais de façon planifiée.
3. L’IA lit ce que l’agent a trouvé, les contrôles et les alertes du serveur, ses incidents des 30 derniers jours et ses recommandations, sans les mots de passe ni les jetons. Elle suggère au plus 10 contrôles qu’aucun d’eux ne couvre. Chacun est vérifié comme un contrôle ajouté à la main, et les autres sont laissés de côté.
4. Chaque suggestion montre le contrôle, sa fréquence, son alerte et « L’IA dit : » suivi de sa raison, affichée en texte brut. « Ajouter » l’ajoute avec son alerte. « Modifier… » permet d’abord de changer ses paramètres, sa fréquence ou ses seuils. « Refuser » la met de côté : à la demande suivante, l’IA voit ce qui a été refusé et ne le suggère plus.

Rien n’est ajouté tant que personne ne clique. Les opérateurs et les administrateurs du site demandent, ajoutent et refusent ; les lecteurs voient les suggestions. Chaque demande, ajout et refus est inscrit au journal d’audit sous `ai_check_suggestion.ask`, `ai_check_suggestion.accept` ou `ai_check_suggestion.refuse`.

## Par l’API

L’API publique fait de même avec une clé d’API dont les domaines comprennent `servers` :

- `GET /api/v1/servers/{id}/recommendations` liste les recommandations d’un serveur.
- `GET /api/v1/sites/{id}/discovery-interval` lit l’intervalle du site, `PUT` avec `{"interval_s": 3600}` le règle (de 60 à 86400 secondes).
- `GET /api/v1/servers/{id}/discovery` indique si l’agent du serveur le suit, et où en est la dernière demande « Analyser maintenant ».
- `POST /api/v1/servers/{id}/discovery/scan` correspond à « Analyser maintenant ». Il répond 202, ou 409 si l’agent est trop ancien ou pas connecté.

Les contrôles suggérés par l’IA demandent une clé d’API dont les domaines comprennent `alerts` :

- `GET /api/v1/servers/{id}/ai-suggestions` liste les suggestions en attente, et `POST` sur le même chemin interroge l’IA. Il répond 409 tant que l’IA ou les suggestions de contrôles sont désactivées, ou qu’une autre demande pour le serveur est en cours.
- `POST /api/v1/servers/{id}/ai-suggestions/{suggestion}/accept` en ajoute une, avec `{}` ou avec `params`, `interval_ms` ou `levels` modifiés ; `POST /api/v1/servers/{id}/ai-suggestions/{suggestion}/refuse` la refuse.

## En cas de problème

**« L’agent n’a pas encore indiqué ce qui tourne sur ce serveur. »** L’agent envoie son premier rapport quelques secondes après sa connexion. Si le message reste, vérifiez sur sa page que le serveur est connecté, et sur le serveur que le service de l’agent tourne : `monitorflow-agent` sous Linux, `MonitorFlowAgent` sous Windows. Un agent Windows qui n’est pas à jour n’indique rien : mettez-le à jour.

**Un service que vous venez d’installer n’apparaît pas.** L’agent le voit à son prochain regard, dans l’intervalle du site. D’ici là, ajoutez le contrôle à la main avec « Ajouter un contrôle ».

**Un logiciel tourne mais n’est pas recommandé.** MonitorFlow recommande des contrôles pour les logiciels qu’il reconnaît à leurs noms de service et à leurs ports habituels. Un programme qui n’a qu’un port inhabituel n’est pas recommandé : ajoutez-lui un contrôle de port à la main.

**« Demander à l’IA » n’apparaît pas.** L’IA n’est pas configurée, ou un administrateur global n’a pas activé « Suggestions de contrôles » dans « Paramètres › IA ». Les lecteurs voient les suggestions sans le bouton.
