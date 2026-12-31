x=a
if (( $# == 0 )); then
  set -o pipefail
  {
    (
      (
        trap 'echo "ERR:$?:$x"' ERR
        (( n+=1 ))
        printf '%s ' "25:$x:$v" >&2
        echo "err:$x" >&2
        trap - ERR
        exit 3
      ) &
      wait "$!"
      echo "wait:$?"
    )
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
else
  echo "no:$x"
fi
