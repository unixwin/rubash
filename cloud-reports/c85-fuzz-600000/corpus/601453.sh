x=by
case "$x" in
  [ab]*)
    {
      for ((i=1;i<=2;i++)); do
        x+=a
        (
          set -m
          (
            printf '%s\n' "44:$x:$i:$j" >&2
            [[ $x = a* ]]
          ) &
          wait %1
          echo "wait:$?"
        )
        if [[ $x = b* ]]; then break; fi
      done
    } &>out
    echo "fd:$?"
    cat out
  ;;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
