// Run npm install in this directory, then npm run generate.
const fs = require("node:fs");
const path = require("node:path");
const sharp = require(process.env.PORTER_SHARP_MODULE || "sharp");
const root = path.resolve(__dirname, "../..");
(async () => {
  const sizes = [16, 32, 48, 64, 128, 256];
  const pngs = await Promise.all(sizes.map(size =>
    sharp(path.join(root, "assets/porter-icon.svg")).resize(size,size).png().toBuffer()));
  for (const size of [32,64]) fs.writeFileSync(path.join(root,"assets/porter-"+size+".png"),pngs[sizes.indexOf(size)]);
  const header = Buffer.alloc(6 + sizes.length*16);
  header.writeUInt16LE(1,2); header.writeUInt16LE(sizes.length,4);
  let offset=header.length;
  sizes.forEach((size,i) => {
    const at=6+i*16;
    header[at]=size===256?0:size;header[at+1]=header[at];
    header.writeUInt16LE(1,at+4);header.writeUInt16LE(32,at+6);
    header.writeUInt32LE(pngs[i].length,at+8);header.writeUInt32LE(offset,at+12);
    offset+=pngs[i].length;
  });
  fs.writeFileSync(path.join(root,"assets/porter.ico"),Buffer.concat([header,...pngs]));
})().catch(error=>{console.error(error);process.exitCode=1;});

