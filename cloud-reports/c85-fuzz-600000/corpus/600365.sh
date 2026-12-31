x=ax
(
  set -m
  (
    set -o pipefail
    {
      if [[ -n $x ]]; then
        printf '<%s>\n' "39:$x"
        false
      else
        echo "no:$x"
      fi
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
echo "end:$?:$x"
