tag=outer
trap 'echo "$tag exit=$?"' EXIT
(tag=inner; trap 'echo "$tag exit=$?"' EXIT; kill -TERM "$BASHPID"; echo unreachable)
echo "$tag saw=$?"
