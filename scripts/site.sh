#!/usr/bin/env bash
# Combines the documentation and the package repository into one site.
set -euo pipefail

if (($# != 3)); then
	echo "usage: $0 DOCS PACKAGES SITE" >&2
	exit 1
fi
docs="$1" packages="$2" site="$3"

mkdir "$site"
cp -R "$docs/." "$site/"
for entry in apt rpm rdu.asc; do
	# Installed systems read these paths: a page must never replace them.
	if [[ -e "$site/$entry" ]]; then
		echo "error: the documentation contains $entry" >&2
		exit 1
	fi
	cp -R "$packages/$entry" "$site/"
done
for file in rdu.asc apt/dists/stable/InRelease rpm/repodata/repomd.xml; do
	if [[ ! -s "$site/$file" ]]; then
		echo "error: the package repository has no $file" >&2
		exit 1
	fi
done
