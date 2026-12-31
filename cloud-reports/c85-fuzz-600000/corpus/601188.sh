x=ax
outer() {
  local x=$1
  inner() {
    local x=$1
    {
      read -r v
      for i in 1 2 3; do
        for j in a b; do
          if (( $# == 0 )); then
            x+=z
            printf '%s\n' "31:$x:$i:$j"
            (( n % 2 ))
          else
            echo "no:$x"
          fi
          if [[ $x = b* ]]; then continue 2; fi
          :
        done
      done
    } >>out 2>&1 <<<"in-$x"
    echo "fd:$?"
    cat out
    return 0
  }
  inner b && echo "yes:$x"
  echo "fn:$?:$x"
}
outer "$x" b
