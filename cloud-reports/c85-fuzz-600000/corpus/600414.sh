x=ax
case "$x$1" in
  a*)
    set -o pipefail
    {
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      x+=z
      printf '<%s>\n' "98:$x:$1:$#"
      [[ $x = a* ]]
      trap - RETURN
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
