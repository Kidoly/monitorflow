---
title: "Comment se connecter à MonitorFlow avec authentik"
description: "Branchez MonitorFlow sur authentik en OpenID Connect : le fournisseur et l’application côté authentik, le fournisseur côté MonitorFlow, les rôles donnés par les groupes et les erreurs courantes."
slug: connexion-avec-authentik
lang: fr
translation: sign-in-with-authentik
---

# Comment se connecter à MonitorFlow avec authentik

Ce guide branche MonitorFlow sur [authentik](https://goauthentik.io) en OpenID Connect.
Testé avec authentik 2026.11 et MonitorFlow 0.13.1.

Ce qui vaut pour tous les fournisseurs, comme l’administrateur local ou les annuaires LDAP, est dans [Comment se connecter à MonitorFlow avec votre propre fournisseur d’identité](connexion-avec-votre-fournisseur.md).

## Avant de commencer

- MonitorFlow doit être joint par une adresse stable, de préférence un nom DNS plutôt qu’une adresse IP. L’URI de redirection en dépend : si l’adresse change, la connexion par authentik casse.
- Il vous faut un administrateur de tout dans MonitorFlow : lui seul ouvre **Paramètres › Connexion**.
- Le serveur central doit joindre authentik en HTTPS, comme les navigateurs. MonitorFlow refuse un émetteur en `http://`.
- Gardez les deux côtés ouverts : l’URI de redirection vient de MonitorFlow, l’identifiant et le secret client viennent d’authentik.

## 1. Côté authentik

### Fournisseur

*Applications › Fournisseurs › Créer › Fournisseur OAuth2/OpenID*

| Champ | Valeur |
| --- | --- |
| Nom | `Provider for MonitorFlow` |
| Flux d’autorisation | `default-provider-authorization-implicit-consent` (ou `default-provider-authorization-explicit-consent` pour afficher un écran de consentement) |
| Type de client | **Confidentiel** |
| URI de redirection | mode **strict**, `https://monitorflow.example.com/api/auth/oidc/callback`, à copier depuis MonitorFlow (voir l’étape 2) |
| Clé de signature | un certificat RSA. Ne la laissez pas vide : sans clé, les jetons sont signés en HS256 avec le secret client, et MonitorFlow refuse HS256. |
| Portées | `openid`, `email`, `profile` (chez authentik, `profile` contient le claim `groups`) |
| Types de grant | **`authorization_code`** et **`refresh_token`** uniquement |
| Mode du sujet | `Basé sur l'ID haché de l'utilisateur` (par défaut). Ne le changez plus une fois des comptes créés : MonitorFlow reconnaît chaque personne à ce sujet. |

**authentik 2026.8 et plus.** Un fournisseur créé par l’API ou par un blueprint peut avoir une liste de *types de grant* vide. authentik renvoie alors `invalid_request` (« The request is otherwise malformed ») dès la demande d’autorisation. Cochez `authorization_code` et `refresh_token`.

### Application

*Applications › Applications › Créer*

- Nom : `MonitorFlow`, slug : `monitorflow` (le slug fait partie de l’adresse de l’émetteur)
- Fournisseur : `Provider for MonitorFlow`
- URL de lancement : `https://monitorflow.example.com/`

### Accès

Liez un groupe (par exemple `monitorflow-admins`) à l’application, dans son onglet *Liaisons de politique / groupe / utilisateur*. Sans liaison, l’accès dépend du réglage par défaut de votre instance : soit tout le monde, soit personne.

Cette liaison décide qui authentik laisse passer. Le rôle de chacun dans MonitorFlow vient ensuite de ses groupes (étape 3).

## 2. Côté MonitorFlow

**Paramètres › Connexion › + Ajouter › OpenID Connect**

| Champ | Valeur |
| --- | --- |
| Nom | `authentik` (la page de connexion affichera « Se connecter avec authentik ») |
| Adresse de l’émetteur | `https://auth.example.com/application/o/monitorflow/`, où `monitorflow` est le slug de l’application. Le `/` final est facultatif. |
| Identifiant client | *Client ID* du fournisseur authentik |
| Secret client | *Client Secret* du fournisseur authentik |
| Avancé › Portées | `openid profile email`. La valeur par défaut, `openid profile email groups`, convient aussi : MonitorFlow ne demande que les portées que le fournisseur annonce. |
| Avancé › Claim des groupes | `groups`, la valeur par défaut |
| Avancé › Autorité de certification | seulement si authentik présente un certificat qu’aucune autorité publique n’a signé (l’autorité, en PEM) |

1. Recopiez l’**URI de redirection** affichée (bouton **Copier**) dans le fournisseur authentik.
2. Choisissez **Tester puis activer** : MonitorFlow lit le document de découverte et les clés de signature d’authentik, vérifie l’identifiant et le secret client, et n’enregistre le fournisseur activé que si le test réussit. **Tester la connexion** lance le test seul.
3. Gardez le compte administrateur local : il reste utilisable si authentik est en panne.

Le test ne passe pas par la page de connexion d’authentik. Une fois les groupes enregistrés (étape 3), essayez une vraie connexion dans une fenêtre de navigation privée.

## 3. Donner des rôles aux groupes

Une fois le fournisseur enregistré, le panneau **Groupes et rôles** apparaît sous son formulaire ; rouvrez-le plus tard avec **Modifier** dans le menu **⋯** du fournisseur. Tant qu’il est vide, personne ne peut se connecter par authentik.

1. Choisissez **Ajouter un groupe**.
2. Sous **Groupe**, saisissez le nom d’un groupe authentik tel que le claim `groups` l’envoie, par exemple `monitorflow-admins`. Majuscules et minuscules ne comptent pas.
3. Sous **Rôle**, choisissez lecteur, opérateur, approbateur ou administrateur.
4. Si MonitorFlow a plusieurs sites ou plusieurs clients, choisissez sous **Où** à quoi le rôle s’applique : **Tout**, tout un client (« Tout acme ») ou un seul site (« Site paris »). Avec un seul site d’une seule entreprise, ce choix n’apparaît pas : le rôle vaut sur tout.
5. Choisissez **Enregistrer les groupes**.

| Rôle | Ce qu’il permet |
| --- | --- |
| Lecteur | Voit les serveurs, les métriques et les incidents. |
| Opérateur | Modifie aussi les alertes et les contrôles, et lance les mises à jour. |
| Approbateur | Approuve aussi les commandes IA à faible impact. |
| Administrateur | Gère aussi les sites, les commandes d’installation et, sur tout, les utilisateurs. |

Par exemple, chez un MSP :

| Groupe | Rôle | Où |
| --- | --- | --- |
| `monitorflow-admins` | administrateur | Tout |
| `monitorflow-ops` | opérateur | Tout acme |
| `helpdesk-paris` | lecteur | Site paris |

Ensuite :

- À sa première connexion, MonitorFlow crée le compte avec le nom d’utilisateur authentik (`preferred_username`) et lui donne les rôles de tous ses groupes de la liste. Une personne membre de `monitorflow-ops` et de `helpdesk-paris` reçoit le rôle opérateur sur tout acme et le rôle lecteur sur le site paris.
- Une personne qui n’est dans aucun de ces groupes ne peut pas se connecter.
- Les rôles suivent les groupes à chaque connexion. Quand vous changez la liste, tous les comptes venus d’authentik reçoivent leurs nouveaux rôles tout de suite, et ceux qui n’en ont plus aucun sont déconnectés.
- Retirer quelqu’un d’un groupe dans authentik compte à sa prochaine connexion à MonitorFlow. Pour lui couper l’accès tout de suite, choisissez **Désactiver** sur son compte, sous **Paramètres › Utilisateurs et rôles** : ses sessions prennent fin.
- Sous **Paramètres › Utilisateurs et rôles**, ces comptes indiquent « Se connecte avec authentik » ; leurs rôles ne se changent pas à la main.

La section « Donner des rôles aux groupes » de [Comment se connecter à MonitorFlow avec votre propre fournisseur d’identité](connexion-avec-votre-fournisseur.md) décrit les mêmes règles pour tous les fournisseurs.

## 4. Dépannage

Les messages des tests viennent du serveur central, en anglais.

| Symptôme | Cause probable | Correction |
| --- | --- | --- |
| Retour sur la page de connexion de MonitorFlow avec « Le fournisseur de connexion est injoignable ou sa réponse a été refusée », et `error=invalid_request` (« The request is otherwise malformed ») dans l’adresse de retour et le journal du serveur central | Aucun type de grant `authorization_code` sur le fournisseur (authentik 2026.8 et plus) | Cocher `authorization_code` et `refresh_token` |
| Page d’erreur authentik « Redirect URI Error » | L’URI ne correspond pas exactement (adresse IP au lieu du nom DNS, port, barre oblique) | Recopier l’URI depuis MonitorFlow, en mode strict |
| authentik refuse l’accès | L’utilisateur n’est pas dans un groupe lié à l’application | Ajouter l’utilisateur au groupe |
| Le test échoue : « Could not reach the provider: … » | Le serveur central ne résout pas ou ne joint pas l’émetteur, ou ne fait pas confiance à son certificat | DNS interne, NAT de retour, champ **Autorité de certification** |
| Le test échoue : « The provider signs ID tokens only with HS256… » ou « The provider publishes no signing key MonitorFlow can use… » | Aucune clé de signature sur le fournisseur authentik | Choisir un certificat dans *Clé de signature* |
| Le test échoue : « The provider's token endpoint is not an https address » (ou un autre point d’accès) | authentik annonce des adresses en `http://`, souvent derrière un reverse proxy | Faire transmettre `X-Forwarded-Proto: https` à authentik par le proxy |
| Le test échoue : « The provider refused the client ID or the client secret » | Identifiant ou secret client erroné | Recopier l’identifiant et le secret |
| Retour sur la page de connexion avec « Le fournisseur de connexion est injoignable ou sa réponse a été refusée », alors que le test avait réussi | Un autre refus pendant la connexion, par exemple un secret changé depuis dans authentik | Le journal du serveur central donne la raison, sur la ligne « OpenID Connect sign-in failed » |
| « Votre compte n’est dans aucun des groupes qui donnent accès à MonitorFlow » | Claim `groups` absent ou vide, ou aucun des groupes de la personne n’est sous **Groupes et rôles** | Vérifier la portée `profile` du fournisseur, l’appartenance aux groupes et leurs noms dans MonitorFlow |
| « Un autre compte porte déjà votre nom » | Un compte MonitorFlow a déjà ce nom d’utilisateur ; MonitorFlow ne rattache jamais un compte authentik à un compte existant par son nom | Renommer ou supprimer l’autre compte |
