x=ax
for ((i=1;i<=2;i++)); do
  if [[ $x = b* ]]; then continue; fi
  if [[ $x = a* ]]; then
    set -T
    trap 'echo "RETURN:$?:$x"' RETURN
    (
      set -m
      (
        case "$x" in
          a*|b*)
            printf '<%s>\n' "71:$?:$x"
            :
          ;;&
          b*|*a) echo "also:$?:$x" ;;
          *) echo "other:$x" ;;
        esac
        exit 0
      ) &
      wait %1
      echo "wait:$?"
    )
    trap - RETURN
  else
    echo "no:$x"
  fi
  echo "iter:$?:$i"
done
