---
title: "Comment voir quels contrôles manquent à un serveur"
description: "Laissez l’agent MonitorFlow trouver les logiciels de chaque serveur Linux, voyez sur la page du serveur les contrôles qu’il leur faut, et choisissez à quelle fréquence les agents regardent."
slug: controles-recommandes
lang: fr
translation: recommended-checks
---

# Comment voir quels contrôles manquent à un serveur

Les serveurs changent : quelqu’un installe Redis, monte un partage de sauvegarde, lance nginx sur un nouveau port. Personne n’ajoute les contrôles, et la première alerte vient des utilisateurs. L’agent MonitorFlow regarde ce qui tourne sur son serveur, et la page du serveur propose les contrôles qui le surveilleraient. Rien n’est ajouté tant que personne ne clique.

## Ce que regarde l’agent

Sous Linux, l’agent liste les services systemd actifs, les ports TCP en écoute et les systèmes de fichiers montés qui portent des données, partages réseau compris. Il envoie ce qu’il a vu au serveur central à son premier regard, quelques secondes après son démarrage, puis dès que cela change, et de nouveau toutes les heures même si rien n’a changé (à chaque regard quand l’intervalle du site est plus long). Un regard lance un seul `systemctl`, lit trois fichiers de `/proc` et regarde si quelques sockets nommés par les règles de découverte existent, comme celui de Docker : son coût ne se remarque pas. Les agents Windows n’indiquent pas encore ce qui tourne.

Le serveur central en tire des recommandations : « PostgreSQL is running » propose un contrôle de son service et du port 5432, un partage monté depuis `nas.example.com` propose de vérifier que le serveur de fichiers répond. Un logiciel qui a déjà ses contrôles n’est pas proposé.

## Voir les recommandations

1. Ouvrez « Parc » et cliquez sur le serveur.
2. Sur son onglet « Capteurs », « Contrôles recommandés » liste chaque recommandation avec ce que l’agent a vu et les contrôles qu’elle ajoute.
3. « Ajouter 2 contrôles » (ou « Ajouter le contrôle ») ajoute ces contrôles avec leurs alertes, comme un ajout à la main. « Modifier… » les montre d’abord dans les champs de « Ajouter un contrôle », pour changer un service, une adresse, la fréquence ou une alerte. « Écarter » masque une recommandation pour ce serveur ; « Afficher les écartés » la montre de nouveau avec « Rétablir ».

Un contrôle qui a besoin de ce que vous seul avez, comme le mot de passe d’une base de données ou un jeton Proxmox VE, ne s’ajoute pas en un clic : son bouton indique « Ajouter le contrôle… » et ouvre ces champs, et rien n’est ajouté avant qu’ils soient remplis. Une recommandation peut aussi dire ce qu’il faut faire à la main, comme créer ce jeton ou permettre à l’agent d’utiliser le socket de Docker.

Les lecteurs voient les recommandations ; les opérateurs et les administrateurs du site les ajoutent et les écartent.

Vous venez d’installer quelque chose ? « Analyser maintenant », en haut du cadre, demande à l’agent de regarder tout de suite au lieu d’attendre l’intervalle du site. Le bouton indique « Analyse en cours… » jusqu’à la réponse de l’agent, en général en quelques secondes, puis le cadre montre ce qu’il a trouvé. La demande est inscrite au journal d’audit sous `discovery.scan`. Pour un agent qui n’est pas à jour, le cadre demande de le mettre à jour, et pour un serveur dont l’agent n’est pas connecté, il le dit.

## Choisir à quelle fréquence les agents regardent

Les agents regardent toutes les 5 minutes, sauf si leur site dit autre chose.

1. Ouvrez « Paramètres › Sites » et cliquez sur « Alertes et contrôles » sous le site.
2. Sous « Contrôles recommandés », choisissez la fréquence : de toutes les minutes à toutes les 24 heures.

Les agents connectés suivent le nouvel intervalle en quelques secondes, compté depuis leur dernier regard. Regardez plus souvent sur un site où les logiciels vont et viennent, moins souvent sur mille serveurs tranquilles. Les agents qui ne sont pas à jour continuent de regarder toutes les 5 minutes : mettez-les à jour pour qu’ils suivent l’intervalle du site.

Les opérateurs et les administrateurs du site le modifient ; le changement est inscrit au journal d’audit sous `site.discovery_interval`.

## Par l’API

L’API publique fait de même avec une clé d’API dont les domaines comprennent `servers` :

- `GET /api/v1/servers/{id}/recommendations` liste les recommandations d’un serveur.
- `GET /api/v1/sites/{id}/discovery-interval` lit l’intervalle du site, `PUT` avec `{"interval_s": 3600}` le règle (de 60 à 86400 secondes).
- `GET /api/v1/servers/{id}/discovery` indique si l’agent du serveur le suit, et où en est la dernière demande « Analyser maintenant ».
- `POST /api/v1/servers/{id}/discovery/scan` correspond à « Analyser maintenant ». Il répond 202, ou 409 si l’agent est trop ancien ou pas connecté.

## En cas de problème

**« L’agent n’a pas encore indiqué ce qui tourne sur ce serveur. »** L’agent envoie son premier rapport quelques secondes après sa connexion. Si le message reste, vérifiez sur sa page que le serveur est connecté, et sur le serveur que le service `monitorflow-agent` tourne.

**Un service que vous venez d’installer n’apparaît pas.** L’agent le voit à son prochain regard, dans l’intervalle du site. D’ici là, ajoutez le contrôle à la main avec « Ajouter un contrôle ».

**Un logiciel tourne mais n’est pas recommandé.** MonitorFlow recommande des contrôles pour les logiciels qu’il reconnaît à leurs noms de service et à leurs ports habituels. Un programme qui n’a qu’un port inhabituel n’est pas recommandé : ajoutez-lui un contrôle de port à la main.
