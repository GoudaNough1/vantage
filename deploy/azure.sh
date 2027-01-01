#!/usr/bin/env bash
# Puts a Vantage relay in your Azure. Run it again to update to the newest one. The address stays the same.
set -euo pipefail

GROUP=vantage
APP=vantage-relay
REGION=${REGION:-eastus2}
IMAGE=ghcr.io/goudanough1/vantage-relay

echo "This goes in the Azure subscription: $(az account show --query name -o tsv)"
echo "It's free for about 200 connected hours a month, and roughly \$14 if a PC stays connected all month."
read -rp "Type yes to go ahead: " answer
[[ $answer == yes ]] || exit 1

az config set extension.use_dynamic_install=yes_without_prompt extension.dynamic_install_allow_preview=true --only-show-errors
for provider in Microsoft.App Microsoft.OperationalInsights; do
	az provider register --namespace $provider --wait
done

if token=$(az containerapp secret show -g $GROUP -n $APP --secret-name token --query value -o tsv 2>/dev/null); then
	echo "Updating the relay..."
	az containerapp update -g $GROUP -n $APP --image $IMAGE --revision-suffix "r$(date +%y%m%d%H%M%S)" -o none --only-show-errors
else
	echo "Setting up the relay. This takes about 3 minutes..."
	token=$(openssl rand -hex 20)
	az group create -n $GROUP -l "$REGION" -o none
	az containerapp env create -g $GROUP -n $GROUP -l "$REGION" --logs-destination none -o none --only-show-errors
	# One copy at most, because the PC and the viewer have to land on the same one.
	az containerapp create -g $GROUP -n $APP --environment $GROUP --image $IMAGE \
		--ingress external --target-port 8080 --cpu 0.25 --memory 0.5Gi --min-replicas 0 --max-replicas 1 \
		--secrets "token=$token" --env-vars RELAY_TOKEN=secretref:token -o none --only-show-errors
fi

host=$(az containerapp show -g $GROUP -n $APP --query properties.configuration.ingress.fqdn -o tsv)
echo "Checking that it answers..."
if ! curl -fsS --retry 8 --retry-delay 5 --retry-all-errors -m 60 "https://$host/health" >/dev/null; then
	echo "It's set up but didn't answer. Look at the vantage-relay app in the Azure portal."
	exit 1
fi
echo
echo "Your relay is ready. Paste this into Vantage on each PC, and keep it private:"
echo
echo "https://$host/$token"
