x=b
if ! false; then
  v=$(
    case "$x" in
      a*|b*)
        for ((i=1;i<=2;i++)); do
          if [[ $x = b* ]]; then break; fi
          printf '%s ' "53:$?:$x"
          false
          echo "iter:$?:$i"
        done
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
  )
  echo "sub:$?:$v"
else
  echo "no:$x"
fi
