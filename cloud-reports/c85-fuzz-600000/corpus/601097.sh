x=ab
i=0
until (( i >= 3 )); do
  (( ++i ))
  if (( i == 2 )); then break; fi
  case "$x$1" in
    a*)
      [[ $x = a* ]] && {
        (( n+=1 ))
        printf '%s\0' "21:$x:$1:$#"
        (( n % 2 ))
      } || echo "fallback:$?"
    ;;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
  :
done
echo "end:$?:$x"
