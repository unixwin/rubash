x=by
set -o pipefail
{
  case "$x$i" in
    a*|b*)
      {
        read -r v
        (
          (
            for i in 1 2 3; do
              for j in a b; do
                x+=a
                printf '%s\n' "32:$x" >&2
                (( n % 2 ))
                if (( i == 2 )); then continue 2; fi
              done
            done
            exit "$?"
          ) &
          wait
          echo "wait:$?"
        )
      } >out 2>&1 <<<"in-$x"
      echo "fd:$?"
      cat out
    ;;
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
