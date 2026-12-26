---
title: "Ajouter un dépôt de paquets : Docker, GitLab ou le vôtre"
description: "Ajoutez à MonitorFlow le dépôt apt ou dnf d’un éditeur en quelques clics, ou n’importe quel autre avec son adresse et sa clé de signature, et choisissez si les serveurs y téléchargent directement ou par le miroir."
slug: ajouter-un-depot-de-paquets
lang: fr
translation: add-a-package-repository
---

# Ajouter un dépôt de paquets : Docker, GitLab ou le vôtre

Votre distribution n’a pas tout : Docker, GitLab, PostgreSQL et bien d’autres publient leurs paquets dans leurs propres dépôts. MonitorFlow connaît les plus courants, et accepte n’importe quel autre dépôt apt ou dnf.

Les dépôts sont dans **Mises à jour › Dépôts de paquets**, aussi accessibles par **Docker, GitLab et autres** sur la page **Miroirs Linux**. Les administrateurs de tout un client ou de l’ensemble peuvent en ajouter.

## Exemple : Docker sur Debian 13

1. Cliquez sur **Ajouter un dépôt**, puis sur **Docker CE**.
2. Dans **Distribution de vos serveurs**, choisissez **Debian 13**. MonitorFlow remplit l’adresse et lit la clé de signature chez Docker.
3. Vérifiez l’empreinte, puis activez **Je fais confiance à cette clé**.
4. Cliquez sur **Ajouter le dépôt**.

Il s’appelle « Docker CE, Debian 13 » ; **Détails** permet de changer ce nom. Des serveurs sous une autre version ont besoin de leur propre dépôt : recommencez pour Ubuntu 24.04. Sous RHEL et ses dérivées, un seul dépôt direct sert toutes les versions, et le formulaire dit lesquelles.

## L’installer sur vos serveurs

Une fois le dépôt ajouté, MonitorFlow demande où l’installer : choisissez un site ou un serveur, puis cliquez sur **Installer**. **Installer sur…**, dans le menu de sa ligne, fait la même chose plus tard.

- Un site le donne à tous ses serveurs qui peuvent l’utiliser, y compris ceux ajoutés plus tard.
- La liste ne propose que les serveurs de son format de paquets. Choisissez ceux de la distribution pour laquelle il est fait : le dépôt de Docker pour Debian 13 n’est pas celui pour Ubuntu 24.04.

**Voir où il en est** ouvre le serveur ou le site, dont les **Dépôts supplémentaires** disent s’il est en place. [Mettre un dépôt de paquets sur vos serveurs](mettre-des-depots-sur-les-serveurs.md) explique chaque état, ce qui est écrit sur le serveur et comment le retirer.

## Exemple : GitLab

Choisissez **GitLab CE**, **GitLab EE** ou **GitLab Runner**, puis la distribution. GitLab signe ses paquets apt et dnf avec des clés différentes : MonitorFlow lit la bonne.

Un logiciel dont plusieurs versions sont prises en charge, comme Kubernetes, MariaDB ou Node.js, demande aussi la **Version**. Un dépôt donne les mises à jour de cette version seulement : pour la suivante, ajoutez son dépôt.

## Exemple : votre propre dépôt

Cliquez sur **Un autre dépôt…**, puis :

1. Dites si vos serveurs sont sous **Debian ou Ubuntu**, ou sous **RHEL, Rocky, AlmaLinux ou Fedora**, et donnez un nom, comme « Outils internes ».
2. Donnez l’**Adresse**. Avec apt, vous pouvez coller la ligne entière de la page d’installation : la suite, les composants et les architectures en sont tirés.

   ```
   deb [arch=amd64] https://packages.example.com/debian trixie main
   ```

   Avec dnf, c’est le `baseurl` du fichier `.repo`, comme `https://packages.example.com/el/$releasever/$basearch`.
3. Donnez la **Clé de signature** : son adresse, comme `https://packages.example.com/key.asc`, ou son texte. Cliquez sur **Lire la clé**, comparez l’empreinte à celle que publie l’éditeur, puis activez **Je fais confiance à cette clé**.
4. Si le dépôt est privé, activez **Ce dépôt demande un identifiant**. L’adresse doit alors commencer par `https://`. L’identifiant est gardé chiffré et n’est jamais réaffiché.

## La clé de signature

Les serveurs n’installent depuis un dépôt que les paquets signés avec sa clé : elle compte donc plus que l’adresse. MonitorFlow montre toujours son empreinte et n’enregistre rien avant votre confirmation.

Pour les dépôts prêts à l’emploi, MonitorFlow compare la clé à celle qu’il connaît et refuse toute autre. Certains éditeurs ne publient pas d’empreinte : le formulaire le dit alors, et précise que MonitorFlow a vérifié que la clé signe bien le dépôt.

## Direct ou par le miroir

| | Direct | Par le miroir |
|---|---|---|
| Qui télécharge | Chaque serveur, chez l’éditeur | Ce serveur MonitorFlow, une fois ; les serveurs prennent les paquets chez lui ou chez leur relais |
| Pour qui | Des serveurs qui ont accès à Internet | Des serveurs sans accès à Internet, et des campagnes qui figent les versions |
| Qui peut l’utiliser | Les serveurs d’un client | Les serveurs de tous les clients |
| Qui l’ajoute | Un administrateur du client | Un administrateur de l’ensemble |

Par le miroir, la liste dit où en est la copie : **À jour**, **Synchronisation en cours** ou **Dernière synchronisation en échec**. **Ouvrir son miroir**, dans le menu de la ligne, donne les détails. Un miroir copie une version et un type de processeur à la fois. Un dépôt sans suite, comme Kubernetes pour Debian et Ubuntu, est seulement direct.

## Le modifier ou le retirer

Les deux sont dans le menu au bout de la ligne. L’adresse et la clé d’un dépôt qui passe par le miroir ne changent pas, car les instantanés du miroir en viennent : ajoutez plutôt un autre dépôt. Un dépôt ne se retire que quand plus rien ne l’utilise, et son miroir part avec lui.

## Par l’API

Tout ce qui précède est dans l’API publique (`/api/v1`), décrite dans son document OpenAPI :

- `GET /api/v1/repositories/templates` liste les dépôts prêts à l’emploi, avec l’adresse et la suite pour chaque distribution.
- `POST /api/v1/repositories/key` lit une clé et répond son empreinte, sans rien enregistrer.
- `GET` et `POST /api/v1/repositories`, puis `GET`, `PATCH` et `DELETE /api/v1/repositories/{id}`, les listent, les ajoutent, les modifient et les retirent.
