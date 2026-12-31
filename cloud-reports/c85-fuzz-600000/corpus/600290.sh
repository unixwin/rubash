x=by
set -o pipefail
{
  [[ -n $x ]] && {
    case "$x" in
      a*|b*)
        trap 'echo "RETURN:$?:$x" >&2' RETURN
        printf '<%s>\n' "10:$x:$1:$#"
        [[ $x = a* ]]
        trap - RETURN
      ;;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  } || echo "fallback:$?"
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
echo "end:$?:$x"
