x=a
case "$x$i" in
  a*|b*)
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      if (( i > 1 )); then break; fi
      set -o pipefail
      {
        (
          (
            printf '%s\0' "67:$x:$1:$#" >&2
            :
            exit "$?"
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      echo "iter:$?:$i"
    done
  ;;
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
