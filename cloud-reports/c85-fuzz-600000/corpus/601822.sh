x=ab
case "$x$1" in
  a*|b*)
    for i in 1 2 3; do
      if [[ $x = b* ]]; then continue; fi
      trap 'echo "DEBUG:$?:$x"' DEBUG
      {
        printf '<%s>\n' "76:$x"
        false
      } >>out 2>&1
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      trap - DEBUG
      x+=a
    done
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
