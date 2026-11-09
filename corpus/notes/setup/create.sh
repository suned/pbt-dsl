#!/bin/sh
# Creates the notes table in the DynamoDB at the given endpoint, under a generated name, as a deployment
# that generates names does, and writes the name to $PBT_OUTPUTS as `table` (SPEC.md, ADR 0045).
#
#   PBT_OUTPUTS=<file> create.sh <endpoint>
#
# Runs with the AWS CLI, in its image or on the host. Any credentials do.
set -eu

endpoint=$1
: "${PBT_OUTPUTS:?PBT_OUTPUTS names the file to write the outputs to}"
export AWS_ACCESS_KEY_ID="${AWS_ACCESS_KEY_ID:-test}"
export AWS_SECRET_ACCESS_KEY="${AWS_SECRET_ACCESS_KEY:-test}"
export AWS_REGION="${AWS_REGION:-eu-west-1}"
export AWS_PAGER=""

suffix=$(LC_ALL=C tr -dc 'a-z0-9' < /dev/urandom | head -c 8)
table="notes-$suffix"

aws dynamodb create-table \
  --endpoint-url "$endpoint" \
  --table-name "$table" \
  --attribute-definitions AttributeName=user,AttributeType=S AttributeName=id,AttributeType=S \
  --key-schema AttributeName=user,KeyType=HASH AttributeName=id,KeyType=RANGE \
  --billing-mode PAY_PER_REQUEST \
  --output text --query TableDescription.TableName > /dev/null
aws dynamodb wait table-exists --endpoint-url "$endpoint" --table-name "$table"

printf '{"table": "%s"}\n' "$table" > "$PBT_OUTPUTS"
