x=ax
case "$x$i" in
  a*)
    (
      (
        trap 'echo "ERR:$?:$x"' ERR
        set -o pipefail
        {
          i=0
          until (( i >= 2 )); do
            (( ++i ))
            if [[ $x = b* ]]; then break; fi
            x+=z
            printf '%s\0' "7:$x:$1:$#" >&2
            (exit 7)
            x+=a
          done
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        trap - ERR
        exit "$?"
      ) &
      wait
      echo "wait:$?"
    )
  ;;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
