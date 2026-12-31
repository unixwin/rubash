x=ab
trap 'echo "ERR:$?:$x"' ERR
set -o pipefail
{
  [[ -n $x ]] && {
    {
      read -r v
      (
        set -m
        (
          x+=z
          printf '%s\0' "72:$x" >&2
          echo "err:$x" >&2
        ) &
        wait -f %+
        echo "wait:$?"
      )
    } &>out <<<"in-$x"
    echo "fd:$?"
    cat out
  } || echo "fallback:$?"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
trap - ERR
echo "end:$?:$x"
