---
title: "Comment utiliser votre abonnement Claude pour l’IA de MonitorFlow"
description: "Laissez l’IA diagnostiquer vos alertes et proposer des corrections avec l’abonnement Claude que vous payez déjà (Pro, Max) : une commande sur le serveur central, pas de clé d’API, les mêmes approbations qu’avec toute IA."
slug: utiliser-votre-abonnement-claude
lang: fr
translation: use-your-claude-subscription
---

# Comment utiliser votre abonnement Claude pour l’IA de MonitorFlow

L’IA de MonitorFlow diagnostique chaque nouvelle alerte et propose des corrections, et des règles décident lesquelles attendent votre approbation. Il lui faut une IA à interroger. Si vous payez déjà un abonnement Claude, comme Pro ou Max, MonitorFlow peut s’en servir au lieu d’une clé d’API : il fait tourner Claude Code sur le serveur central, connecté à votre propre compte. Ce que l’IA consomme est pris sur les limites de votre abonnement, sans seconde facture.

## Ce que vous obtenez

- **Pas de clé d’API ni de facture en plus.** Les requêtes de l’IA passent par votre abonnement Claude.
- **La même sécurité qu’avec toute IA.** Claude Code tourne avec tous ses propres outils désactivés : il ne peut ni lancer une commande, ni lire un fichier, ni ouvrir une page web. Il ne fait que répondre, et MonitorFlow vérifie ce qu’il propose avec les mêmes règles, approbations et journal d’audit que pour toute autre IA.
- **Une seule commande pour l’installer**, et le reste dans l’interface web.
- **Votre connexion reste la vôtre.** Vous vous connectez sur la page d’Anthropic, dans Claude Code. MonitorFlow ne voit jamais votre mot de passe, votre code ni votre jeton, et les garde hors de ses sauvegardes.

## Avant de commencer

- Un serveur central installé avec l’installateur, donc sous Docker, et mis à jour en version 0.16.3 ou plus récente.
- Un abonnement Claude qui comprend Claude Code, comme Pro ou Max.
- Un terminal sur la machine du serveur central, en root ou membre de son groupe `docker`, pour une commande.
- Le serveur central joint `claude.ai`, `downloads.claude.ai` et `api.anthropic.com` en HTTPS (port 443).
- Un navigateur sur n’importe quel appareil, pour vous connecter à Claude.

**Pour qui.** Les limites des abonnements Claude supposent l’usage ordinaire d’une seule personne. Cela convient à vos propres serveurs : un homelab, ou une petite entreprise où c’est vous qui recevez les alertes. Quand une équipe compte sur MonitorFlow, choisissez plutôt **Anthropic** avec une clé d’API. Les abonnements Max, Ultra et Team comprennent des crédits d’API mensuels, qu’une clé de l’organisation Console liée utilise.

## Mise en place

**Vous installez MonitorFlow maintenant ?** À la fin, l’installateur demande « Sign in to a Claude subscription now? » (se connecter à un abonnement Claude maintenant ?). Répondez `y` et suivez ce qu’il affiche : ce sont les étapes 2 et 3 ci-dessous. Faites ensuite les étapes 1, 4, 5 et 6 dans l’interface web.

1. Dans MonitorFlow, ouvrez **Paramètres › IA** et choisissez **Abonnement Claude** sous **Quelle IA**.
2. Sur la machine du serveur central, lancez la commande que la page affiche :

   ```sh
   sudo docker exec -it monitorflow-server-1 monitorflow-server claude-login
   ```

   Elle installe Claude Code s’il n’est pas encore là, avec l’installateur d’Anthropic, puis lance la connexion de Claude Code.
3. Ouvrez le lien qu’elle affiche dans un navigateur, connectez-vous à votre compte Claude et autorisez l’accès. Copiez le code qu’Anthropic affiche et collez-le dans le terminal.
4. De retour sur la page, qui se met à jour toute seule en quelques secondes : elle indique **Connecté**, avec votre compte et votre abonnement.
5. Choisissez un modèle. Claude Opus 5.5 donne les meilleurs diagnostics ; Sonnet 5.5 et Haiku 5.5 consomment moins de votre abonnement.
6. Cliquez sur **Tester**, puis sur **Activer l’IA**.

Dès lors, chaque nouvelle alerte reçoit un diagnostic, et vous pouvez écrire à l’IA depuis la page de l’incident. Sur les serveurs qui acceptent les commandes IA, l’IA propose aussi des commandes, classées et approuvées exactement comme celles de toute autre IA.

## Ce qu’elle consomme de votre abonnement

Chaque étape d’un incident est une requête à Claude : un diagnostic, la commande suivante et ce qu’a donné la précédente, ou une réponse à votre message. Ces requêtes sont prises sur les limites d’usage de votre abonnement, les mêmes que pour votre propre usage de Claude. Quand l’abonnement atteint sa limite, l’IA attend qu’elle se réinitialise : en attendant, l’incident passe à une personne, et **Tester** indique que la limite est atteinte. Pour consommer moins, choisissez Sonnet 5.5 ou Haiku 5.5.

Les contrôles suggérés par l’IA ne coûtent rien tant que personne ne les demande. Un administrateur global active **Suggestions de contrôles** sur la page IA, sous la langue des diagnostics, désactivé par défaut. Dès lors, chaque clic sur **Demander à l’IA** dans l’onglet **Capteurs** d’un serveur est une requête, faite à ce moment-là seulement et jamais de façon planifiée. Les contrôles que l’IA suggère attendent une personne, qui ajoute, modifie ou refuse chacun d’eux.

## Changer de compte ou se déconnecter

```sh
sudo docker exec -it monitorflow-server-1 monitorflow-server claude-logout
```

Relancez ensuite `claude-login` pour vous connecter avec un autre compte. Pour ne plus utiliser votre abonnement, choisissez une autre IA dans **Paramètres › IA** ou désactivez l’IA, puis déconnectez-vous.

## Quand ça ne marche pas

- **Le test dit que Claude Code n’est pas installé, ou pas connecté** : relancez la commande de l’étape 2.
- **L’installation échoue** : le serveur central doit joindre `claude.ai` et `downloads.claude.ai` en HTTPS. Ouvrez-les dans le pare-feu, puis relancez la commande.
- **La limite d’usage est atteinte** : attendez que la limite de votre abonnement se réinitialise, choisissez un modèle plus petit, ou choisissez **Anthropic** avec une clé d’API.
- **Le modèle n’est pas dans votre abonnement** : choisissez-en un autre.
- **La page signale un compte Anthropic Console** : vous vous êtes connecté avec un compte Console, donc ce que consomme l’IA est facturé à l’usage de l’API, pas pris sur votre abonnement. Déconnectez-vous, relancez `claude-login` et connectez-vous avec votre compte Claude.
- **Après la restauration d’une sauvegarde sur une autre machine** : les sauvegardes ne contiennent pas votre connexion Claude. Relancez la commande de l’étape 2.
- **Plusieurs serveurs centraux** (édition Enterprise) : chacun fait tourner son propre Claude Code. Lancez la commande sur chaque machine.

## Pour les administrateurs

- Claude Code vit dans le volume Docker `claude`, monté sur `/var/lib/monitorflow/claude` dans le conteneur du serveur, et se met à jour tout seul. Ce volume n’est pas dans les sauvegardes.
- Chaque exécution lance Claude Code sans outils, sans serveurs MCP, sans fichiers de réglages, avec un environnement vidé et un répertoire de travail vide. Deux au plus tournent en même temps, et chacune s’arrête au délai de l’IA (`request_timeout`, 300 secondes par défaut).
- L’historique de l’incident et le journal d’audit nomment l’IA `claude-subscription/<model>`.
- Dans `server.toml`, `[ai] provider = "claude_subscription"` fait la même chose sans l’interface web, et `claude_home` indique où vit Claude Code.
- Cela suit les règles d’Anthropic pour Claude Code dans d’autres produits : vous vous connectez vous-même, par le parcours d’Anthropic, à Claude Code tel qu’Anthropic le publie. La conception est dans l’[ADR-0222](../../adr/0222-ai-through-a-claude-subscription.md).
