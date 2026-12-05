typedef unsigned int u32; typedef unsigned long long u64;
/* schoolbook n x n limb multiplication, 32-bit limbs, as a zkVM guest would do without a precompile */
static void mul(const u32*a,const u32*b,u32*r,int n){
  for(int i=0;i<2*n;i++) r[i]=0;
  for(int i=0;i<n;i++){ u64 carry=0; u32 ai=a[i];
    for(int j=0;j<n;j++){ u64 t=(u64)ai*b[j]+r[i+j]+carry; r[i+j]=(u32)t; carry=t>>32; }
    r[i+n]=(u32)carry; }
}
static u32 A[128],Bv[128],R[256];
void run_init(void){ for(int i=0;i<128;i++){A[i]=0x9e3779b9u*(i+1);Bv[i]=0x7f4a7c15u*(i+3);} }
void run_mul(u32 n){ mul(A,Bv,R,(int)n); }
