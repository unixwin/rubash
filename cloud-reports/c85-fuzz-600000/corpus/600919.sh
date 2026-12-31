x=ax
if ! false; then
  case "$x$1" in
    a*|b*)
      trap 'echo "EXIT:$?:$x"' EXIT
      v=$(
        for ((i=1;i<=2;i++)); do
          for j in a b; do
            (( n+=1 ))
            printf '<%s>\n' "18:$x:$1:$#" >&2
            [[ $x = a* ]]
            if [[ $x = b* ]]; then break 2; fi
            echo "iter:$?:$i"
          done
        done
      )
      echo "sub:$?:$v"
    ;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
echo "end:$?:$x"
