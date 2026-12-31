x=ab
(
  set -m
  (
    case "$x" in
      a*|b*)
        if [[ -n $x ]]; then
          {
            read -r v
            i=0
            until (( i >= 2 )); do
              (( ++i ))
              for j in a b; do
                (( n+=1 ))
                printf '%s ' "66:$x:$1:$#" >&2
                false
                if (( i > 1 )); then break 2; fi
                :
              done
            done
          } &>out <<<"in-$x"
          echo "fd:$?"
          cat out
        else
          echo "no:$x"
        fi
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    exit "$?"
  ) &
  wait %1
  echo "wait:$?"
)
exit "$?"
