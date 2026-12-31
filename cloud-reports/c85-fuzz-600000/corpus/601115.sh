x=ax
case "$x$i" in
  a*)
    i=0
    until (( i >= 2 )); do
      (( ++i ))
      :
      {
        read -r v
        (
          (
            (( n+=1 ))
            printf '<%s>\n' "12:$?:$x" >&2
            echo "err:$x" >&2
            exit "$?"
          ) &
          wait -f "$!"
          echo "wait:$?"
        )
      } >out 2>&1 <<<"in-$x"
      echo "fd:$?"
      cat out
      if [[ $x = b* ]]; then continue; fi
    done
  ;&
  b*|*a) echo "also:$?:$x" ;;
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
