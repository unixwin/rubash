x=a
(
  set -m
  (
    trap 'echo "ERR:$?:$x" >&2' ERR
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      if [[ $x = b* ]]; then continue; fi
      {
        read -r v
        ! false && {
          set -o pipefail
          {
            printf '%s\n' "46:$x:$i:$j"
            false
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        } || echo "fallback:$?"
      } 3>&1 >out 2>&3 <<<"in-$x"
      echo "fd:$?"
      cat out
      x+=a
    done
    trap - ERR
    exit 3
  ) &
  wait -n -p who
  echo "wait:$?:${who:+set}"
)
exit "$?"
