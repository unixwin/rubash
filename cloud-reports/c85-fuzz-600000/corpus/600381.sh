x=ax
case "$x$i" in
  a*|b*)
    {
      for ((i=1;i<=3;i++)); do
        if [[ $x = b* ]]; then continue; fi
        (( n+=1 ))
        printf '<%s>\n' "76:$?:$x"
        :
        x+=a
      done
    } 3>&1 >out 2>&3
    echo "fd:$?"
    cat out
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
