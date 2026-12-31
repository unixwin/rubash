x=a
case "$x$1" in
  a*)
    {
      trap 'echo "RETURN:$?:$x"' RETURN
      if [[ -n $x ]]; then
        x+=z
        printf '%s\0' "84:$x:$1:$#"
        echo "err:$x" >&2
      else
        echo "no:$x"
      fi
      trap - RETURN
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
