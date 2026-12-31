x=b
(
  set -m
  (
    v=$(
      case "$x" in
        a|b?)
          {
            (( n+=1 ))
            printf '%s\0' "46:$x:$1:$#"
            (exit 6)
          } &>out
          echo "fd:$?"
          cat out
        ;&
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
    )
    echo "sub:$?:$v"
  ) &
  wait -f "$!"
  echo "wait:$?"
)
