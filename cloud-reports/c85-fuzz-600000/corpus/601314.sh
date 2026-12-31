x=ax
for ((i=1;i<=2;i++)); do
  case "$x$i" in
    a*)
      [[ -n $x ]] && {
        trap 'echo "EXIT:$?:$x"' EXIT
        (( n+=1 ))
        printf '<%s>\n' "73:$x:$i:$j"
        false
      } || echo "fallback:$?"
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
  if [[ $x = b* ]]; then break; fi
  :
done
