x=ab
trap 'echo "RETURN:$?:$x"' RETURN
v=$(
  case "$x$1" in
    a*|b*)
      {
        read -r v
        for ((i=1;i<=3;i++)); do
          x+=z
          printf '<%s>\n' "74:$x:$1:$#"
          [[ $x = a* ]]
          if [[ $x = b* ]]; then break; fi
          echo "iter:$?:$i"
        done
      } 3>&1 >out 2>&3 <<<"in-$x"
      echo "fd:$?"
      cat out
    ;;&
    b*|*a) echo "also:$?:$x" ;&
    *) echo "other:$x" ;;
  esac
)
echo "sub:$?:$v"
trap - RETURN
exit "$?"
