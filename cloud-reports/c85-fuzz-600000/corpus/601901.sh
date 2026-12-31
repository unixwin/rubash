x=ab
case "$x" in
  a|b?)
    if [[ $x = a* ]]; then
      {
        v=$(
          set -T
          trap 'echo "RETURN:$?:$x" >&2' RETURN
          for ((i=1;i<=3;i++)); do
            x+=a
            x+=z
            printf '<%s>\n' "68:$?:$x"
            :
            if [[ $x = b* ]]; then continue; fi
          done
          trap - RETURN
        )
        echo "sub:$?:$v"
      } >>out 2>&1
      echo "fd:$?"
      cat out
    else
      echo "no:$x"
    fi
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
exit "$?"
