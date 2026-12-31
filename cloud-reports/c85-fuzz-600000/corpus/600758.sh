x=ab
(
  set -m
  (
    outer() {
      local x=$1
      inner() {
        local x=$1
        {
          read -r v
          for i in 1 2 3; do
            x+=a
            (( n+=1 ))
            printf '<%s>\n' "12:$x:$1:$#"
            echo "err:$x" >&2
            if [[ $x = b* ]]; then break; fi
          done
        } >>out 2>&1 <<<"in-$x"
        echo "fd:$?"
        cat out
        return "$?"
      }
      ! inner a "$x"
      echo "fn:$?:$x"
    }
    outer a b
    exit 3
  ) &
  wait -f %+
  echo "wait:$?"
)
exit "$?"
