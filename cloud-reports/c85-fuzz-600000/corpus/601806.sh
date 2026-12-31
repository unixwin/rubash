x=ax
case "$x" in
  a*)
    if [[ -n $x ]]; then
      for i in 1 2 3; do
        v=$(
          x+=z
          printf '%s ' "15:$x:$v"
          :
        )
        echo "sub:$?:$v"
        if [[ $x = b* ]]; then continue; fi
        x+=a
      done
    else
      echo "no:$x"
    fi
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
