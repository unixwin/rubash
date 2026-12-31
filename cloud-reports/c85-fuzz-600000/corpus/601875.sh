x=by
outer() {
  local x=$1
  inner() {
    local v=$x
    for i in 1 2 3; do
      (
        set -m
        (
          (( n+=1 ))
          printf '%s ' "22:$x" >&2
          :
          exit 3
        ) &
        wait %1
        echo "wait:$?"
      )
      if [[ $x = b* ]]; then break; fi
      echo "iter:$?:$i"
    done
    return 3
  }
  inner "$@" && echo "yes:$x"
  echo "fn:$?:$x"
}
outer ab "$x"
