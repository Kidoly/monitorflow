import type { Catalog, Translation } from "../catalog";

/** Why a message did not leave: what a test of a channel, a phone or an endpoint answers. */
export const en = {
  noAnswer: "No answer from {host} within {seconds} seconds. Check the address and port, and that this server can reach it.",
  connect: "Could not connect to {host}: {cause}",
  request: "The request to {host} failed: {cause}",
  smtp: "Could not send through {host}: {cause}",
  "cause.refused": "nothing accepts connections at this address and port. Check them, and that the service runs ({detail}).",
  "cause.timeout": "the address does not answer. Check it, and the firewalls on the way ({detail}).",
  "cause.route": "this server has no network route to it ({detail}).",
  "cause.name": "this name is unknown. Check its spelling, and the DNS of this server ({detail}).",
  "cause.certificate": "this server does not trust its certificate ({detail}).",
  "cause.reset": "the other side cut the connection ({detail}).",
  redirect: "{host} answered {status}, a redirect, which is not followed: enter the final URL.",
  answered: "{host} answered {status}.",
  answeredText: "{host} answered {status}: {text}",
  privateAddress: "{host} is a private address, which only a global administrator can allow.",
  noPublicAddress:
    "{host} does not resolve to a public address: it is a private address, or the name does not exist. Only a global administrator can allow private addresses.",
  tls: "The secure connection to {host} failed ({detail}). Port 465 expects TLS from the start, 587 STARTTLS.",
  tlsUnavailable: "Cannot use TLS with {host}: {detail}",
  password: "{host} refused the username or password ({detail}).",
  refusedEmail: "{host} refused the email ({detail}).",
  noStartTls: "{host} does not offer STARTTLS, which a password needs; use port 465 if it speaks TLS ({detail}).",
  notAnAddress: "“{address}” is not an email address.",
  emailNotBuilt: "The email could not be built: {detail}",
  noEmailChannel:
    "No email channel can send it yet. An administrator adds one under Notifications; its mail server also writes to people on call.",
  noWebhookUrl: "This channel has no webhook URL: edit it and paste one.",
  limited: "{service} is limiting messages from this webhook; it asked to wait {seconds} seconds.",
  slackGone: "Slack no longer knows this webhook: it was removed, or its app was. Create a new one and paste its URL.",
  slackArchived: "The Slack channel of this webhook is archived. Unarchive it or create a new webhook.",
  slackNoChannel: "The Slack channel of this webhook no longer exists. Create a new webhook.",
  slackForbidden: "Slack does not allow this webhook to post in its channel.",
  discordGone:
    "Discord no longer knows this webhook: it was deleted, or its URL changed. Copy its URL again from the channel's Integrations settings.",
  teamsGone:
    "Teams refused this URL: the workflow was deleted or its URL changed, or it does not accept requests from anyone. Check the workflow's trigger.",
  pluginOff: "The {name} plugin is turned off, removed, or not allowed for what this channel covers.",
  phoneGone:
    "The push service no longer knows this phone. Open MonitorFlow on it and turn notifications on again.",
} as const satisfies Catalog;

export const fr: Translation<typeof en> = {
  noAnswer:
    "Aucune réponse de {host} en {seconds} secondes. Vérifiez l’adresse et le port, et que ce serveur peut le joindre.",
  connect: "Connexion à {host} impossible : {cause}",
  request: "La requête vers {host} a échoué : {cause}",
  smtp: "Envoi par {host} impossible : {cause}",
  "cause.refused":
    "rien n’accepte de connexion à cette adresse et sur ce port. Vérifiez-les, et que le service fonctionne ({detail}).",
  "cause.timeout": "l’adresse ne répond pas. Vérifiez-la, ainsi que les pare-feu sur le chemin ({detail}).",
  "cause.route": "ce serveur n’a pas de route réseau vers cette adresse ({detail}).",
  "cause.name": "ce nom est inconnu. Vérifiez son orthographe et le DNS de ce serveur ({detail}).",
  "cause.certificate": "ce serveur ne fait pas confiance à son certificat ({detail}).",
  "cause.reset": "l’autre côté a coupé la connexion ({detail}).",
  redirect: "{host} a répondu {status}, une redirection, qui n’est pas suivie : saisissez l’URL finale.",
  answered: "{host} a répondu {status}.",
  answeredText: "{host} a répondu {status} : {text}",
  privateAddress: "{host} est une adresse privée, que seul un administrateur global peut autoriser.",
  noPublicAddress:
    "{host} ne mène pas à une adresse publique : c’est une adresse privée, ou le nom n’existe pas. Seul un administrateur global peut autoriser les adresses privées.",
  tls: "La connexion sécurisée à {host} a échoué ({detail}). Le port 465 attend TLS dès le début, le 587 STARTTLS.",
  tlsUnavailable: "TLS impossible avec {host} : {detail}",
  password: "{host} a refusé le nom d’utilisateur ou le mot de passe ({detail}).",
  refusedEmail: "{host} a refusé l’e-mail ({detail}).",
  noStartTls:
    "{host} ne propose pas STARTTLS, indispensable avec un mot de passe ; utilisez le port 465 s’il accepte TLS ({detail}).",
  notAnAddress: "« {address} » n’est pas une adresse e-mail.",
  emailNotBuilt: "L’e-mail n’a pas pu être préparé : {detail}",
  noEmailChannel:
    "Aucun canal e-mail ne peut encore l’envoyer. Un administrateur en ajoute un dans Notifications ; son serveur de messagerie écrit aussi aux personnes d’astreinte.",
  noWebhookUrl: "Ce canal n’a pas d’URL de webhook : modifiez-le et collez-en une.",
  limited: "{service} limite les messages de ce webhook ; il demande d’attendre {seconds} secondes.",
  slackGone:
    "Slack ne connaît plus ce webhook : il a été supprimé, ou son application l’a été. Créez-en un nouveau et collez son URL.",
  slackArchived: "Le canal Slack de ce webhook est archivé. Désarchivez-le ou créez un nouveau webhook.",
  slackNoChannel: "Le canal Slack de ce webhook n’existe plus. Créez un nouveau webhook.",
  slackForbidden: "Slack n’autorise pas ce webhook à publier dans son canal.",
  discordGone:
    "Discord ne connaît plus ce webhook : il a été supprimé, ou son URL a changé. Copiez de nouveau son URL depuis les paramètres Intégrations du salon.",
  teamsGone:
    "Teams a refusé cette URL : le workflow a été supprimé, son URL a changé, ou il n’accepte pas les requêtes de tout le monde. Vérifiez le déclencheur du workflow.",
  pluginOff: "Le plugin {name} est désactivé, supprimé, ou non autorisé pour ce que ce canal couvre.",
  phoneGone:
    "Le service de notifications ne connaît plus ce téléphone. Ouvrez-y MonitorFlow et réactivez les notifications.",
};
