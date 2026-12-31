x=by
i=0
while (( i < 3 )); do
  (( ++i ))
  (
    (
      if (( $# == 0 )); then
        outer() {
          local x=$1
          inner() {
            local x=$1
            {
              read -r v
              v=$(
                printf '%s\n' "22:$x:$1:$#" >&2
                (( n % 2 ))
              )
              echo "sub:$?:$v"
            } 3>out 2>&1 >&3 <<<"in-$x"
            echo "fd:$?"
            cat out
            return 0
          }
          inner "$@"
          echo "fn:$?:$x"
        }
        outer ab "$x"
      else
        echo "no:$x"
      fi
      exit 0
    ) &
    wait -f "$!"
    echo "wait:$?"
  )
  if [[ $x = b* ]]; then break; fi
  echo "iter:$?:$i"
done
