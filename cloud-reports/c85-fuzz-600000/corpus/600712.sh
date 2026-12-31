x=a
{
  [[ -n $x ]] && {
    v=$(
      trap 'echo "ERR:$?:$x" >&2' ERR
      case "$x" in
        a|b?)
          printf '%s\0' "98:$x:$v"
          (exit 2)
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      trap - ERR
    )
    echo "sub:$?:$v"
  } || echo "fallback:$?"
} >>out 2>&1
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
echo "end:$?:$x"
