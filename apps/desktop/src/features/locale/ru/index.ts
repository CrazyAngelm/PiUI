import { acpRu } from './acp';
import { activityRu } from './activity';
import { attentionRu } from './attention';
import { boardRu } from './board';
import { branchRu } from './branch';
import { chatRu } from './chat';
import { chatFilesRu } from './chatFiles';
import { chatPipelinesRu } from './chatPipelines';
import { classicRu } from './classic';
import { dictationRu } from './dictation';
import { executorsRu } from './executors';
import { feedRu } from './feed';
import { fusionRu } from './fusion';
import { harnessesRu } from './harnesses';
import { interactiveRu } from './interactive';
import { linksRu } from './links';
import { macrosRu } from './macros';
import { marksRu } from './marks';
import { modelsRu } from './models';
import { nanoRu } from './nano';
import { pluginsRu } from './plugins';
import { reasoningRu } from './reasoning';
import { releaseRu } from './release';
import { runsRu } from './runs';
import { sessionRu } from './session';
import { subpipelinesRu } from './subpipelines';
import { teamRu } from './team';
import { triggersRu } from './triggers';
import { webDialogRu } from './webDialog';
import { webSendRu } from './webSend';
import { workbenchRu } from './workbench';

/** Russian UI copy kept per feature area, so parallel work does not share one file. */
export const featureRu: Readonly<Record<string, string>> = {
  ...acpRu,
  ...activityRu,
  ...attentionRu,
  ...boardRu,
  ...branchRu,
  ...chatRu,
  ...chatFilesRu,
  ...chatPipelinesRu,
  ...classicRu,
  ...dictationRu,
  ...executorsRu,
  ...feedRu,
  ...fusionRu,
  ...harnessesRu,
  ...interactiveRu,
  ...linksRu,
  ...macrosRu,
  ...marksRu,
  ...modelsRu,
  ...nanoRu,
  ...pluginsRu,
  ...reasoningRu,
  ...releaseRu,
  ...runsRu,
  ...sessionRu,
  ...subpipelinesRu,
  ...teamRu,
  ...triggersRu,
  ...webDialogRu,
  ...webSendRu,
  ...workbenchRu,
};
