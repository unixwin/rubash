x=ax
v=$(
  outer() {
    local x=$1
    inner() {
      local x=$1
      ! false && {
        for i in 1 2 3; do
          for j in a b; do
            if (( i == 2 )); then break 2; fi
            (( n+=1 ))
            printf '%s\0' "67:$?:$x"
            :
            echo "iter:$?:$i"
          done
        done
      } || echo "fallback:$?"
    }
    inner b || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer a b
)
echo "sub:$?:$v"
