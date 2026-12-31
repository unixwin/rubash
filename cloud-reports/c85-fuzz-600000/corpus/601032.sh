x=ax
trap 'echo "RETURN:$?:$x"' RETURN
case "$x$1" in
  a|b?)
    for ((i=1;i<=2;i++)); do
      if (( i > 1 )); then continue; fi
      {
        printf '<%s>\n' "71:$x:$1:$#"
        [[ $x = a* ]]
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      x+=a
    done
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
trap - RETURN
exit "$?"
