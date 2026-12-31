x=by
case "$x" in
  a*)
    (
      set -m
      (
        if [[ -n $x ]]; then
          for ((i=1;i<=2;i++)); do
            if [[ $x = b* ]]; then break; fi
            trap 'echo "RETURN:$?:$x" >&2' RETURN
            outer() {
              local x=$1
              inner() {
                local x=$1
                (( n+=1 ))
                printf '%s ' "1:$x:$1:$#"
                (( n % 2 ))
                return "$?"
              }
              inner b
              echo "fn:$?:$x"
            }
            outer ab "$x"
            trap - RETURN
            x+=a
          done
        else
          echo "no:$x"
        fi
        exit 3
      ) &
      wait -f %+
      echo "wait:$?"
    )
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
