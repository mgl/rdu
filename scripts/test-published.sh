#!/usr/bin/env bash
# Installs a published version as the documentation describes, then uses it.
# The package test configures the system: run it as root in a disposable container.
set -euo pipefail

if [[ $# -ne 2 || ! $1 =~ ^(package|archive|image)$ ]]; then
	echo "Usage: $0 package|archive|image VERSION" >&2
	exit 2
fi
kind="$1" version="$2"
site=https://mgl.github.io/rdu
fetch=(curl -fsSL --retry 5 --retry-all-errors)
work="$(mktemp -d)"
trap 'rm -rf -- "$work"' EXIT

# Runs the given command, which starts rdu, on a tree whose content is known.
check() {
	local data="$1" output
	shift
	[[ "$("$@" --version)" == "rdu $version" ]] ||
		{ echo "expected version $version, got $("$@" --version)" >&2; exit 1; }
	output="$("$@" -n --top 1 "$data")"
	echo "$output"
	grep -q '1\.0 MiB .*large file' <<< "$output" ||
		{ echo "the scan did not find the largest file" >&2; exit 1; }
}

mkdir -p "$work/data/nested"
head -c 1048576 /dev/urandom > "$work/data/nested/large file"
echo small > "$work/data/small"
chmod -R a+rX "$work"

# Installs the version before this one, if the repository has it, then upgrades.
# Takes the published versions, the separator between name and version, and the
# package manager's command.
install_and_upgrade() {
	local versions="$1" separator="$2" previous
	shift 2
	versions="$(grep . <<< "$versions" | sort -Vu)"
	grep -Fxq "$version" <<< "$versions" ||
		{ printf '%s is not in the repository:\n%s\n' "$version" "$versions" >&2; exit 1; }
	previous="$(grep -Fx -B 1 "$version" <<< "$versions" | head -n 1)"
	if [[ "$previous" != "$version" ]]; then
		"$@" install -y "rdu$separator$previous"
		[[ "$(rdu --version)" == "rdu $previous" ]]
		echo "upgrading from $previous"
	fi
}

case "$kind" in
package)
	if command -v apt-get > /dev/null; then
		export DEBIAN_FRONTEND=noninteractive
		apt-get update
		apt-get install -y ca-certificates curl
		install -d -m 755 /etc/apt/keyrings
		"${fetch[@]}" "$site/rdu.asc" > /etc/apt/keyrings/rdu.asc
		echo "deb [signed-by=/etc/apt/keyrings/rdu.asc] $site/apt stable main" \
			> /etc/apt/sources.list.d/rdu.list
		apt-get update --error-on=any
		install_and_upgrade "$(apt-cache madison rdu | awk '{ print $3 }')" = apt-get
		apt-get install -y rdu
	else
		cat > /etc/yum.repos.d/rdu.repo <<-REPO
			[rdu]
			name=rdu
			baseurl=$site/rpm
			enabled=1
			gpgcheck=1
			repo_gpgcheck=1
			gpgkey=$site/rdu.asc
		REPO
		versions="$(dnf -q -y repoquery --repo rdu --showduplicates --qf '%{version}\n' rdu)"
		install_and_upgrade "$versions" - dnf
		# On an installed package, only `upgrade` moves to the new version.
		if command -v rdu > /dev/null; then dnf upgrade -y rdu; else dnf install -y rdu; fi
	fi
	check "$work/data" rdu
	;;
archive)
	target="$(uname -m)-unknown-linux-musl"
	base="https://github.com/mgl/rdu/releases/download/v$version"
	cd "$work"
	"${fetch[@]}" -O "$base/rdu-$target.tar.gz" -O "$base/SHA256SUMS"
	grep "  rdu-$target.tar.gz$" SHA256SUMS | sha256sum --check --strict -
	tar -xzf "rdu-$target.tar.gz" rdu
	check "$work/data" ./rdu
	;;
image)
	check /data docker run --rm --read-only --network none --cap-drop ALL \
		--user "$(id -u):$(id -g)" -v "$work/data:/data:ro" "ghcr.io/mgl/rdu:$version"
	;;
esac
echo "published $kind $version works"
