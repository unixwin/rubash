x=ax
trap 'echo "EXIT:$?:$x" >&2' EXIT
{
  case "$x" in
    a*|b*)
      [[ -n $x ]] && {
        (
          set -m
          (
            {
              read -r v
              (( n+=1 ))
              printf '%s\n' "27:$x:$1:$#" >&2
              (( n % 2 ))
            } &>out <<<"in-$x"
            echo "fd:$?"
            cat out
          ) &
          wait
          echo "wait:$?"
        )
      } || echo "fallback:$?"
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
