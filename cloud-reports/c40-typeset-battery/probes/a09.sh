# Compound initialization and element append with integer mode
declare -ia points=('4*5' [4]='8-1')
points[4]+=2+3
declare -p points
