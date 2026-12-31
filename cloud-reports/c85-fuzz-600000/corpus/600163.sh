x=ab
{
  [[ -n $x ]] && {
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    case "$x" in
      a*)
        (
          (
            x+=z
            printf '%s\n' "66:$x:$1:$#" >&2
            (( n % 2 ))
            exit 0
          ) &
          wait "$!"
          echo "wait:$?"
        )
      ;;&
      b*|*a) echo "also:$?:$x" ;&
      *) echo "other:$x" ;;
    esac
    trap - ERR
  } || echo "fallback:$?"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
