x=b
case "$x$1" in
  a*|b*)
    if ! false; then
      for ((i=1;i<=3;i++)); do
        x+=a
        trap 'echo "ERR:$?:$x"' ERR
        {
          read -r v
          v=$(
            (( n+=1 ))
            printf '%s\0' "89:$x:$i:$j"
            false
          )
          echo "sub:$?:$v"
        } &>out <<<"in-$x"
        echo "fd:$?"
        cat out
        trap - ERR
        if (( i > 1 )); then break; fi
      done
    else
      echo "no:$x"
    fi
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
