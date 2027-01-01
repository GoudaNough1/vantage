#!/usr/bin/env bash
# Puts the Vantage website in your own Azure, where only you can sign in. Run it again any time to get the
# newest version or renew the sign-in. Your PCs and the address stay the same.
set -euo pipefail

GROUP=vantage
APP=vantage-relay
LOGIN=Vantage
REGION=${REGION:-eastus2}
IMAGE=ghcr.io/goudanough1/vantage-relay

owner=$(az ad signed-in-user show --query id -o tsv)
tenant=$(az account show --query tenantId -o tsv)
echo "Only this account will be able to sign in:  $(az ad signed-in-user show --query userPrincipalName -o tsv)"
echo "It goes in this Azure subscription:         $(az account show --query name -o tsv)"
echo "It should cost close to nothing. Waiting is free, and the website only runs while you use it."
read -rp "Type yes to go ahead: " answer
[[ $answer == yes ]] || exit 1

say() { echo; echo "$1"; }
quiet() { "$@" -o none --only-show-errors; }

az config set extension.use_dynamic_install=yes_without_prompt extension.dynamic_install_allow_preview=true --only-show-errors
say "Getting Azure ready..."
for provider in Microsoft.App Microsoft.OperationalInsights Microsoft.SignalRService Microsoft.Storage; do
	az provider register --namespace $provider --wait
done
quiet az group create -n $GROUP -l "$REGION"
# Names that everybody on Azure shares have to be different for each person, but the same every time you run this.
unique=$(az group show -n $GROUP --query id -o tsv | sha256sum | cut -c1-12)
store=vantage$unique
waiting=vantage-$unique

say "Setting up where your PCs wait..."
if ! az webpubsub show -g $GROUP -n "$waiting" -o none 2>/dev/null; then
	quiet az webpubsub create -g $GROUP -n "$waiting" -l "$REGION" --sku Free_F1
fi
connection=$(az webpubsub key show -g $GROUP -n "$waiting" --query primaryConnectionString -o tsv)

say "Setting up the list of PCs..."
quiet az storage account create -g $GROUP -n "$store" -l "$REGION" --sku Standard_LRS --kind StorageV2 \
	--min-tls-version TLS1_2 --allow-blob-public-access false --https-only true
key=$(az storage account keys list -g $GROUP -n "$store" --query '[0].value' -o tsv)
quiet az storage container create -n vantage --account-name "$store" --account-key "$key"
if [[ $(az storage blob exists --account-name "$store" --account-key "$key" -c vantage -n known.json --query exists -o tsv) != true ]]; then
	quiet az storage blob upload --account-name "$store" --account-key "$key" -c vantage -n known.json --data '{}' --no-progress
fi
until=$(date -u -d '+5 years' +%Y-%m-%dT%H:%MZ)
pass=$(az storage blob generate-sas --account-name "$store" --account-key "$key" -c vantage -n known.json \
	--permissions rcw --expiry "$until" --https-only -o tsv)
memory="https://$store.blob.core.windows.net/vantage/known.json?$pass"

say "Setting up the website. The first time takes about 3 minutes..."
if ! az containerapp env show -g $GROUP -n $GROUP -o none 2>/dev/null; then
	quiet az containerapp env create -g $GROUP -n $GROUP -l "$REGION" --logs-destination none
fi
domain=$(az containerapp env show -g $GROUP -n $GROUP --query properties.defaultDomain -o tsv)
site="https://$APP.$domain"

client=$(az ad app list --filter "displayName eq '$LOGIN'" --query "[?contains(web.redirectUris, '$site/signed-in')].appId | [0]" -o tsv)
if [[ -z $client ]]; then
	client=$(az ad app create --display-name $LOGIN --sign-in-audience AzureADMyOrg \
		--web-redirect-uris "$site/signed-in" --query appId -o tsv)
fi
if ! az ad sp show --id "$client" -o none 2>/dev/null; then
	quiet az ad sp create --id "$client"
fi
secret=$(az ad app credential reset --id "$client" --display-name website --years 2 --query password -o tsv --only-show-errors)
# Keeping this one means nobody has to sign in again after an update.
session=$(az containerapp secret show -g $GROUP -n $APP --secret-name session-key --query value -o tsv 2>/dev/null || openssl rand -hex 32)

secrets=("client-secret=$secret" "session-key=$session" "waiting=$connection" "memory=$memory")
settings=(
	AUTHORITY="https://login.microsoftonline.com/$tenant" CLIENT_ID="$client" OWNER_ID="$owner"
	CLIENT_SECRET=secretref:client-secret SESSION_KEY=secretref:session-key
	WAITING=secretref:waiting MEMORY=secretref:memory
)
if az containerapp show -g $GROUP -n $APP -o none 2>/dev/null; then
	quiet az containerapp secret set -g $GROUP -n $APP --secrets "${secrets[@]}"
	quiet az containerapp update -g $GROUP -n $APP --image $IMAGE --min-replicas 0 --max-replicas 1 \
		--revision-suffix "r$(date +%y%m%d%H%M%S)" --replace-env-vars "${settings[@]}"
else
	# One copy at most, because both ends of a connection have to land on the same one.
	quiet az containerapp create -g $GROUP -n $APP --environment $GROUP --image $IMAGE \
		--ingress external --target-port 8080 --cpu 0.25 --memory 0.5Gi --min-replicas 0 --max-replicas 1 \
		--secrets "${secrets[@]}" --env-vars "${settings[@]}"
fi

say "Checking that it answers..."
for _ in {1..18}; do
	if [[ $(curl -fsS -m 30 "$site/health" 2>/dev/null) == ok ]]; then
		echo
		echo "Vantage is ready. Open this on any of your PCs and sign in:"
		echo
		echo "    $site"
		echo
		echo "The Microsoft sign-in needs renewing by $(date -d '+2 years' '+%B %Y'). Running this again does it."
		exit 0
	fi
	sleep 10
done
echo "It's set up but it didn't answer. This is what it said last:"
az containerapp logs show -g $GROUP -n $APP --tail 20 2>/dev/null || echo "(nothing)"
exit 1
